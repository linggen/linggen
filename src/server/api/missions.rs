use crate::engine::permission::PermissionMode;
use crate::extensions::missions::{self, MissionDraft, MissionPermission};
use crate::server::chat::run_calls;
use crate::server::{ServerEvent, ServerState};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use std::sync::Arc;


/// 409 for a change a skill mission's owner refuses (its file is the
/// skill's), else `fallback`.
fn status_for(e: &anyhow::Error, fallback: StatusCode) -> StatusCode {
    if e.downcast_ref::<missions::SkillOwned>().is_some()
        || e.downcast_ref::<missions::BuiltInOwned>().is_some()
    {
        StatusCode::CONFLICT
    } else {
        fallback
    }
}

/// A mission's `permission.mode`: a mode as `PermissionMode` prints it,
/// above chat (`write` is refused here).
fn mission_mode(mode: PermissionMode) -> bool {
    mode != PermissionMode::Chat
}

fn validate_mode(mode: &str) -> Result<(), String> {
    if PermissionMode::parse(mode).is_some_and(mission_mode) {
        return Ok(());
    }
    let allowed: Vec<&str> = PermissionMode::ALL
        .into_iter()
        .filter(|m| mission_mode(*m))
        .map(PermissionMode::as_str)
        .collect();
    Err(format!("Invalid permission.mode '{mode}'. Allowed: {}", allowed.join(", ")))
}

/// GET /api/missions — list all global missions.
pub(crate) async fn list_missions(State(state): State<Arc<ServerState>>) -> impl IntoResponse {
    match state.missions.list_all_missions() {
        Ok(missions) => {
            let listed: Vec<serde_json::Value> =
                missions.iter().map(|m| with_last_run(&state, m)).collect();
            Json(serde_json::json!({ "missions": listed })).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to list missions: {}", e),
        )
            .into_response(),
    }
}

/// A mission as the list shows it, with its newest run that ran (skips left
/// out) as `last_run`: when, its status, and how many tool calls failed in
/// it — so the list can mark a run that had something go wrong.
fn with_last_run(
    state: &ServerState,
    mission: &crate::engine::mission::record::Mission,
) -> serde_json::Value {
    let mut value = serde_json::to_value(mission).unwrap_or_default();
    let last = state
        .missions
        .list_mission_runs(&mission.id)
        .ok()
        .and_then(|runs| runs.into_iter().find(|r| !r.skipped));
    if let (Some(obj), Some(run)) = (value.as_object_mut(), last) {
        obj.insert(
            "last_run".into(),
            serde_json::json!({
                "run_id": run.run_id,
                "triggered_at": run.triggered_at,
                "status": run.status,
                "failure_count": run.failure_count,
                "hit_limit": run.hit_limit,
                "session_id": run.session_id,
            }),
        );
    }
    value
}

#[derive(Deserialize)]
pub(crate) struct CreateMissionRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    schedule: String,
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    model: Option<String>,
    /// Working directory. Accepts legacy `project` alias during Phase 1.
    #[serde(default, alias = "project")]
    cwd: Option<String>,
    /// Default mode applied to every entry in `permission_paths` if those
    /// entries are bare strings. Web UI sends a single mode + a list of
    /// paths; the handler converts that into per-path grants. Allowed
    /// values: "read", "edit"/"write", "admin".
    #[serde(default)]
    permission_mode: Option<String>,
    #[serde(default)]
    permission_paths: Option<Vec<String>>,
    #[serde(default)]
    permission_warning: Option<String>,
    /// Legacy mission mode: "agent" | "app".
    /// Phase 1 compat: "app" rejected.
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    kickoff: Option<Vec<String>>,
    #[serde(default)]
    allowed_tools: Option<Vec<String>>,
}

/// POST /api/missions
pub(crate) async fn create_mission(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<CreateMissionRequest>,
) -> impl IntoResponse {
    if let Err(e) = missions::validate_cron(&req.schedule) {
        return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
    }
    if let Some(ref m) = req.permission_mode {
        if let Err(e) = validate_mode(m) {
            return (StatusCode::BAD_REQUEST, e).into_response();
        }
    }

    // Legacy mode handling — kept to absorb old UI payloads.
    let mode = req.mode.as_deref().unwrap_or("agent");
    if mode == "app" {
        return (
            StatusCode::BAD_REQUEST,
            "mode: app is no longer supported".to_string(),
        )
            .into_response();
    }

    let prompt = req.prompt.unwrap_or_default();
    let prompt_is_empty = prompt.trim().is_empty();

    if mode == "agent" && prompt_is_empty {
        return (
            StatusCode::BAD_REQUEST,
            "Mission requires a prompt body".to_string(),
        )
            .into_response();
    }

    // Resolve permission block: convert (mode, paths) from the API into
    // per-path PathGrants. If the request omits permission entirely, the
    // mission gets an empty permission block (no grants — caller must list
    // paths explicitly).
    let permission = match build_permission(
        req.permission_mode.as_deref(),
        req.permission_paths.clone(),
        req.permission_warning.clone(),
    ) {
        Ok(p) => p,
        Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
    };

    let draft = MissionDraft {
        name: req.name,
        description: req.description,
        schedule: Some(req.schedule),
        prompt: if prompt_is_empty { None } else { Some(prompt) },
        enabled: Some(true),
        cwd: Some(req.cwd.clone()),
        model: Some(req.model),
        kickoff: req.kickoff,
        allowed_tools: req.allowed_tools,
        permission: Some(permission),
        project: Some(req.cwd),
        ..Default::default()
    };

    match state.missions.create_mission(draft) {
        Ok(mission) => {
            let _ = state.events_tx.send(ServerEvent::StateUpdated);
            Json(mission).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to create mission: {}", e),
        )
            .into_response(),
    }
}

/// Paths are granted at the mode the request names; none is assumed.
const PATHS_NEED_A_MODE: &str = "permission_paths needs a permission_mode";

fn build_permission(
    mode: Option<&str>,
    paths: Option<Vec<String>>,
    warning: Option<String>,
) -> Result<Option<MissionPermission>, String> {
    use crate::extensions::skills::PathGrant;
    // Web UI still sends (mode, paths[]) as parallel fields. Apply the
    // single mode to every path to produce per-path grants. If both are
    // absent, return None — caller decides whether to materialize a
    // default empty block.
    let path_list = paths.unwrap_or_default();
    if mode.is_none() && path_list.is_empty() && warning.is_none() {
        return Ok(None);
    }
    let m = match mode {
        Some(m) => m.to_string(),
        None if path_list.is_empty() => String::new(),
        None => return Err(PATHS_NEED_A_MODE.into()),
    };
    Ok(Some(MissionPermission {
        paths: path_list
            .into_iter()
            .map(|p| PathGrant {
                path: p,
                mode: m.clone(),
            })
            .collect(),
        warning,
    }))
}

/// A PUT's permission fields applied to the mission's `existing` grants:
/// `None` when it names none.
fn permission_update(
    existing: Option<MissionPermission>,
    mode: Option<&str>,
    paths: Option<Vec<String>>,
    warning: Option<String>,
) -> Result<Option<Option<MissionPermission>>, String> {
    if mode.is_none() && paths.is_none() && warning.is_none() {
        return Ok(None);
    }
    if paths.is_some() && mode.is_none() {
        return Err(PATHS_NEED_A_MODE.into());
    }
    let mut grants = existing.unwrap_or_default();
    match (mode, paths) {
        (Some(mode), Some(paths)) => {
            grants.paths = build_permission(Some(mode), Some(paths), None)?
                .map(|built| built.paths)
                .unwrap_or_default();
        }
        (Some(mode), None) => {
            for grant in &mut grants.paths {
                grant.mode = mode.to_string();
            }
        }
        _ => {}
    }
    if warning.is_some() {
        grants.warning = warning;
    }
    Ok(Some(Some(grants)))
}

#[derive(Deserialize)]
pub(crate) struct UpdateMissionRequest {
    #[serde(default)]
    name: Option<Option<String>>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    schedule: Option<String>,
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    model: Option<Option<String>>,
    #[serde(default, alias = "project")]
    cwd: Option<Option<String>>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    permission_mode: Option<String>,
    #[serde(default)]
    permission_paths: Option<Vec<String>>,
    #[serde(default)]
    permission_warning: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    kickoff: Option<Vec<String>>,
    #[serde(default)]
    allowed_tools: Option<Vec<String>>,
}

/// PUT /api/missions/:id
pub(crate) async fn update_mission(
    State(state): State<Arc<ServerState>>,
    Path(id): Path<String>,
    Json(req): Json<UpdateMissionRequest>,
) -> impl IntoResponse {
    if let Some(ref s) = req.schedule {
        if let Err(e) = missions::validate_cron(s) {
            return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
        }
    }
    if let Some(ref m) = req.permission_mode {
        if let Err(e) = validate_mode(m) {
            return (StatusCode::BAD_REQUEST, e).into_response();
        }
    }
    if req.mode.as_deref() == Some("app") {
        return (
            StatusCode::BAD_REQUEST,
            "mode: app is no longer supported".to_string(),
        )
            .into_response();
    }

    // Unwrap Option<Option<String>> for name; other Option<Option<T>> fields
    // are passed through directly.
    let name_draft = req.name;

    let existing = state
        .missions
        .get_mission(&id)
        .ok()
        .flatten()
        .and_then(|m| m.permission);
    let permission_update = match permission_update(
        existing,
        req.permission_mode.as_deref(),
        req.permission_paths,
        req.permission_warning,
    ) {
        Ok(update) => update,
        Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
    };

    // cwd alias: update cwd and the legacy `project` field together so both
    // stay in sync through the Phase 1 migration window.
    let cwd_pair = req.cwd.clone();

    let draft = MissionDraft {
        name: name_draft.and_then(|n| n),
        description: req.description,
        schedule: req.schedule,
        prompt: req.prompt,
        enabled: req.enabled,
        cwd: cwd_pair.clone(),
        model: req.model,
        kickoff: req.kickoff,
        allowed_tools: req.allowed_tools,
        permission: permission_update,
        project: cwd_pair,
        ..Default::default()
    };

    match state.missions.update_mission(&id, draft) {
        Ok(mission) => {
            let _ = state.events_tx.send(ServerEvent::StateUpdated);
            Json(mission).into_response()
        }
        Err(e) => {
            let fallback = if e.to_string().contains("not found") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            let status = status_for(&e, fallback);
            (status, format!("Failed to update mission: {}", e)).into_response()
        }
    }
}

/// DELETE /api/missions/:id
pub(crate) async fn delete_mission(
    State(state): State<Arc<ServerState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match state.missions.delete_mission(&id) {
        Ok(()) => {
            let _ = state.events_tx.send(ServerEvent::StateUpdated);
            Json(serde_json::json!({ "ok": true })).into_response()
        }
        Err(e) => (
            status_for(&e, StatusCode::INTERNAL_SERVER_ERROR),
            format!("Failed to delete mission: {}", e),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct MissionFileQuery {
    id: String,
}

#[derive(Deserialize)]
pub(crate) struct MissionFileWriteRequest {
    id: String,
    content: String,
}

/// GET /api/mission-file?id=<id> — raw mission.md content.
/// Powers the Web UI's raw-markdown mission editor (CM6Editor + live preview).
pub(crate) async fn get_mission_file(
    State(state): State<Arc<ServerState>>,
    Query(query): Query<MissionFileQuery>,
) -> impl IntoResponse {
    match state.missions.read_mission_raw(&query.id) {
        Ok(Some(content)) => Json(serde_json::json!({
            "id": query.id,
            "content": content,
        }))
        .into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "Mission not found".to_string()).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to read mission file: {}", e),
        )
            .into_response(),
    }
}

/// POST /api/mission-file — upsert a mission by raw mission.md content.
/// The mission id is taken from the request body and used as the directory
/// name under `~/.linggen/missions/<id>/mission.md`. Frontmatter `name`
/// is decorative — the id is the source of truth for routing.
pub(crate) async fn upsert_mission_file(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<MissionFileWriteRequest>,
) -> impl IntoResponse {
    let id = req.id.trim();
    if id.is_empty() {
        return (StatusCode::BAD_REQUEST, "id is required".to_string()).into_response();
    }
    if id.contains('/') || id.contains('\\') || id == "." || id == ".." {
        return (StatusCode::BAD_REQUEST, "invalid mission id".to_string()).into_response();
    }
    match state.missions.write_mission_raw(id, &req.content) {
        Ok(mission) => {
            let _ = state.events_tx.send(ServerEvent::StateUpdated);
            Json(mission).into_response()
        }
        Err(e) => (status_for(&e, StatusCode::BAD_REQUEST), e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct TriggerMissionRequest {
    #[serde(default)]
    project_root: Option<String>,
    /// Optional target day (`YYYY-MM-DD`). Swaps in the mission's
    /// day-scoped kickoff (`kickoff-day` frontmatter) — the memory
    /// app's calendar dream button passes this.
    #[serde(default)]
    day: Option<String>,
    /// The user clicked and is watching (the calendar day-click sends
    /// true): AskUser joins the run's tool scope and, with `day`, the
    /// mission's `kickoff-attended` variant is used.
    #[serde(default)]
    attended: bool,
}

/// How a programmatic trigger ended. Shared by the HTTP handler and the
/// MCP dream tools — one code path, one set of guards.
pub(crate) enum TriggerOutcome {
    Started { session_id: Option<String> },
    NotFound,
    InFlight,
    BadDay(String),
    Internal(String),
}

/// The body of a mission trigger, callable from inside the process (the
/// `/mcp` dream tools) as well as from the HTTP handler below. Everything
/// the handler guaranteed still holds: reload-from-disk, the early
/// in-flight check, day validation, session pre-create, kickoff seeding,
/// events, and the async dispatch.
pub(crate) async fn trigger_mission_core(
    state: &Arc<ServerState>,
    id: &str,
    project_root: Option<String>,
    day: Option<String>,
    attended: bool,
) -> TriggerOutcome {
    // Refresh from disk so a manual trigger picks up in-flight edits to
    // mission.md (kickoff, body, allowed-tools, etc.) without a daemon
    // restart. Falls back to the cached copy if the file is gone.
    let mission = match state.missions.reload_one(id) {
        Some(m) => m,
        None => match state.missions.get_mission(id) {
            Ok(Some(m)) => m,
            Ok(None) => return TriggerOutcome::NotFound,
            Err(e) => return TriggerOutcome::Internal(e.to_string()),
        },
    };

    // In-flight check BEFORE pre-creating the session: a skipped
    // trigger must not leave an orphan empty session row behind
    // (observed 2026-07-06 — manual trigger while a run was live).
    // The guard inside dispatch stays authoritative; this early check
    // avoids the pre-created session in the common case.
    if crate::extensions::missions::scheduler::mission_in_flight(&mission.id) {
        return TriggerOutcome::InFlight;
    }

    // Validate the optional target day early — a malformed date must not
    // reach the kickoff template.
    let day = match day.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(d) if chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok() => Some(d.to_string()),
        Some(d) => return TriggerOutcome::BadDay(d.to_string()),
        None => None,
    };

    // Determine project root: from request, mission cwd (or legacy project), or env cwd.
    // Expand `~` and `$VAR` so `cwd: ~/.linggen` resolves to an absolute path
    // the agent's Bash tool can spawn in.
    let raw_cwd = project_root
        .or_else(|| mission.cwd.clone())
        .or_else(|| mission.project.clone())
        .unwrap_or_else(|| {
            std::env::current_dir()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
        });
    let root = crate::util::resolve_path(std::path::Path::new(&raw_cwd));
    let project_path = root.to_string_lossy().to_string();

    state
        .manager
        .update_agent_activity(&project_path, &mission.agent_id)
        .await;

    // Pre-create the session BEFORE emitting `MissionTriggered`. The UI
    // needs the session id immediately so the new session row appears in
    // the sidebar at click time, not at completion time.
    let session_id = crate::extensions::missions::scheduler::create_mission_session(state.manager.global_sessions, &mission);

    // Persist the first kickoff message as a user turn so the UI has something
    // to show when it loads the session. The mission body lives in the system
    // prompt (via active_mission, set by the scheduler) — duplicating it here
    // would mean the agent sees the instructions twice and the transcript is
    // cluttered. The remaining kickoff items are seeded into the engine's
    // kickoff_queue by the scheduler and drain one-per-assistant-final-reply.
    if let Some(ref sid) = session_id {
        let kickoff = crate::extensions::missions::scheduler::mission_kickoff_messages(
            &mission,
            day.as_deref(),
            attended,
        );
        if let Some(first) = kickoff.first() {
            let _ = state.manager.global_sessions.add_chat_message(
                sid,
                &crate::state_fs::sessions::ChatMsg {
                    run_id: None,
                    via: None,
                    via_note: None,
                    agent_id: mission.agent_id.clone(),
                    from_id: "user".to_string(),
                    to_id: mission.agent_id.clone(),
                    content: first.clone(),
                    timestamp: crate::util::now_ts_secs(),
                    is_observation: false,
                    client_id: None,
                    failed: false,
                    images: Vec::new(),
                    place: None,
                    heard: false,
                    side: None,
                    offers: Vec::new(),
                },
            );
        }
    }

    // Now emit MissionTriggered with the real session id, and a
    // `StateUpdated` to nudge the session list to refresh. The UI
    // listens for both: MissionTriggered tells the active workspace to
    // route into this session; StateUpdated triggers a sessions re-fetch
    // so the new row shows up in the sidebar immediately.
    let _ = state.events_tx.send(ServerEvent::MissionTriggered {
        mission_id: mission.id.clone(),
        agent_id: mission.agent_id.clone(),
        project_root: project_path.clone(),
        session_id: session_id.clone(),
    });
    let _ = state.events_tx.send(ServerEvent::StateUpdated);

    let state_clone = state.clone();
    let session_id_clone = session_id.clone();
    let day_clone = day.clone();

    tokio::spawn(async move {
        crate::extensions::missions::scheduler::dispatch_mission_prompt_public(
            state_clone.scheduler_host(),
            root,
            &project_path,
            &mission,
            session_id_clone,
            day_clone,
            attended,
        )
        .await;
    });

    TriggerOutcome::Started { session_id }
}

/// POST /api/missions/:id/trigger — run a mission immediately
pub(crate) async fn trigger_mission(
    State(state): State<Arc<ServerState>>,
    Path(id): Path<String>,
    Json(req): Json<TriggerMissionRequest>,
) -> impl IntoResponse {
    match trigger_mission_core(&state, &id, req.project_root, req.day, req.attended).await {
        TriggerOutcome::Started { session_id } => Json(
            serde_json::json!({ "ok": true, "message": "Mission triggered", "session_id": session_id }),
        )
        .into_response(),
        TriggerOutcome::NotFound => {
            (StatusCode::NOT_FOUND, "Mission not found".to_string()).into_response()
        }
        TriggerOutcome::InFlight => (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "ok": false,
                "in_flight": true,
                "message": "A run of this mission is already in flight",
            })),
        )
            .into_response(),
        TriggerOutcome::BadDay(d) => (
            StatusCode::BAD_REQUEST,
            format!("invalid day '{d}' — expected YYYY-MM-DD"),
        )
            .into_response(),
        TriggerOutcome::Internal(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// GET /api/missions/sessions/state?mission_id=xxx&session_id=xxx — read mission session messages
pub(crate) async fn get_mission_session_state(
    State(state): State<Arc<ServerState>>,
    Query(q): Query<MissionSessionQuery>,
) -> impl IntoResponse {
    let Some(session_id) = q.session_id.filter(|s| !s.is_empty()) else {
        return Json(serde_json::json!({ "messages": [] })).into_response();
    };
    let Some(_mission_id) = q.mission_id.filter(|s| !s.is_empty()) else {
        return Json(serde_json::json!({ "messages": [] })).into_response();
    };

    let messages = state
        .manager
        .global_sessions
        .get_chat_history(&session_id)
        .unwrap_or_default();

    let running = run_calls::session_running(&state.manager, &session_id).await;
    let mut mapped = run_calls::with_run_calls(
        messages,
        running,
        |m, calls| {
            if m.is_observation {
                return None;
            }
            let cleaned =
                crate::engine::tool_render::sanitize_message_for_ui(&m.from_id, &m.content)?;
            let meta = serde_json::json!({
                "id": format!("msg-{}", m.timestamp),
                "from": m.from_id,
                "to": m.to_id,
                "ts": m.timestamp,
                "task_id": null,
                "client_id": m.client_id
            });
            Some(serde_json::json!([
                run_calls::with_tools(meta, m.run_id.as_deref(), calls),
                cleaned
            ]))
        },
        |run| serde_json::json!([run.meta(), ""]),
    );
    // A notice said aloud while the person was away marks its run's reply.
    crate::server::resident::mark_rows(&session_id, mapped.iter_mut().filter_map(|row| row.get_mut(0)));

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
pub(crate) struct MissionSessionQuery {
    #[serde(default)]
    mission_id: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct PaginationQuery {
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    offset: Option<usize>,
}

/// GET /api/missions/:id/runs?limit=N&offset=N
pub(crate) async fn list_mission_runs(
    State(state): State<Arc<ServerState>>,
    Path(id): Path<String>,
    Query(page): Query<PaginationQuery>,
) -> impl IntoResponse {
    match state
        .missions
        .list_mission_runs_paginated(&id, page.limit, page.offset)
    {
        Ok(runs) => Json(serde_json::json!({ "runs": runs })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to list mission runs: {}", e),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod permission_tests {
    use super::*;
    use crate::extensions::skills::PathGrant;

    fn grants(paths: &[(&str, &str)], warning: Option<&str>) -> MissionPermission {
        MissionPermission {
            paths: paths
                .iter()
                .map(|(p, m)| PathGrant {
                    path: p.to_string(),
                    mode: m.to_string(),
                })
                .collect(),
            warning: warning.map(str::to_string),
        }
    }

    fn pairs(p: &MissionPermission) -> Vec<(String, String)> {
        p.paths
            .iter()
            .map(|g| (g.path.clone(), g.mode.clone()))
            .collect()
    }

    /// What a mission's `permission_mode` takes, for every mode word and the
    /// hosts' words, and what it says of the rest.
    #[test]
    fn a_mission_mode_is_read_edit_or_admin() {
        for word in ["read", "edit", "admin"] {
            assert_eq!(validate_mode(word), Ok(()), "{word}");
        }
        for word in ["chat", "write", "Admin", "", "plan", "default", "acceptEdits", "auto", "bypassPermissions"] {
            assert_eq!(
                validate_mode(word),
                Err(format!("Invalid permission.mode '{word}'. Allowed: read, edit, admin")),
            );
        }
    }

    #[test]
    fn a_partial_permission_update_changes_only_the_field_it_names() {
        let had = grants(&[("/a", "read"), ("/b", "read")], Some("careful"));

        let mode_only = permission_update(Some(had.clone()), Some("edit"), None, None)
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            pairs(&mode_only),
            vec![("/a".into(), "edit".into()), ("/b".into(), "edit".into())]
        );
        assert_eq!(mode_only.warning.as_deref(), Some("careful"));

        let warning_only = permission_update(Some(had.clone()), None, None, Some("new".into()))
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(pairs(&warning_only), pairs(&had));
        assert_eq!(warning_only.warning.as_deref(), Some("new"));

        let both = permission_update(
            Some(had.clone()),
            Some("admin"),
            Some(vec!["/c".into()]),
            None,
        )
        .unwrap()
        .unwrap()
        .unwrap();
        assert_eq!(pairs(&both), vec![("/c".into(), "admin".into())]);
        assert_eq!(both.warning.as_deref(), Some("careful"));

        assert!(permission_update(Some(had), None, None, None)
            .unwrap()
            .is_none());
    }

    #[test]
    fn paths_without_a_mode_are_refused() {
        assert!(permission_update(None, None, Some(vec!["/a".into()]), None).is_err());
        assert!(build_permission(None, Some(vec!["/a".into()]), None).is_err());
        assert!(build_permission(Some("read"), Some(vec!["/a".into()]), None).is_ok());
    }
}
