use crate::extensions::agents::parse_agent_markdown;
use crate::server::chat::helpers::{emit_queue_updated, queue_key};
use crate::server::{ServerEvent, ServerState};
use crate::state_fs::StateFile;
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;

use super::{canonical_project_root, ProjectQuery};

#[derive(Deserialize)]
pub(crate) struct TaskRequest {
    project_root: String,
    agent_id: String,
    task: String,
}

pub(crate) async fn set_task(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<TaskRequest>,
) -> impl IntoResponse {
    let root = PathBuf::from(&req.project_root);

    match state
        .manager
        .get_or_create_session_agent("default", &root, &req.agent_id)
        .await
    {
        Ok(agent) => {
            let mut engine = agent.lock().await;
            engine.set_task(req.task.clone());

            // Persist planning task — all agents can finalize now.
            {
                if let Ok(ctx) = state.manager.get_or_create_project(root).await {
                    let planning_task = StateFile::PmTask {
                        id: format!("plan-{}", crate::util::now_ts_secs()),
                        status: "active".to_string(),
                        assigned_tasks: Vec::new(),
                    };
                    let _ = ctx
                        .state_fs
                        .write_file("active.md", &planning_task, &req.task);
                    let _ = state.events_tx.send(ServerEvent::StateUpdated);
                }
            }

            StatusCode::OK.into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct CancelRunRequest {
    run_id: String,
    /// The caller's person (the channel and the LAN gate set it): a run in
    /// a day is stopped only by its own person.
    #[serde(default)]
    user_id: Option<String>,
}

#[derive(Serialize)]
struct CancelRunResponse {
    status: String,
}

pub(crate) async fn cancel_agent_run(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<CancelRunRequest>,
) -> impl IntoResponse {
    // A run is stopped only by a person shown to own its session; a run no
    // session can be found for, only by the builder.
    let asker = crate::server::person::Person::from_wire(req.user_id.as_deref());
    let session = state
        .manager
        .run_store
        .get_run(&req.run_id)
        .map(|r| r.session_id);
    let theirs = match &session {
        Some(sid) => crate::server::day_session::may_enter(sid, &asker),
        None => asker.is_owner(),
    };
    if !theirs {
        return (StatusCode::FORBIDDEN, "that session is another person's").into_response();
    }
    // Stop in the chat stops what the chat shows running, the text side; a
    // live talk ends only by its own End (design-one-agent-many-models § 8).
    let talk = session.as_deref().and_then(crate::server::resident::running_talk);
    if talk.is_some_and(|talk| talk.run().as_deref() == Some(req.run_id.as_str())) {
        stop_the_text_side(&state, session.as_deref().unwrap_or_default(), &req.run_id).await;
        let _ = state.events_tx.send(ServerEvent::StateUpdated);
        return Json(CancelRunResponse { status: "ok".to_string() }).into_response();
    }
    match state.manager.cancel_run_tree(&req.run_id).await {
        Ok(runs) => {
            drop_pending_asks(&state, &runs).await;

            // No Idle from here: a cancel only flags the runs, and each one
            // still unwinds — its tool's failed update, its turn's end — and
            // says Idle itself when it is over (`finish_agent_run`). An Idle
            // sent now closed the page's turn early, so those last events
            // landed after it: the tool stayed "running" and a second, empty
            // bubble opened, unlike the saved session.
            //
            // Queued messages deliberately SURVIVE a cancel (CC-style
            // interrupt): each queued send has a task parked on the engine
            // lock, and cancellation terminates the run promptly, so the
            // parked task acquires the lock and delivers its message as the
            // next turn. Dropping a queued message is a separate, explicit verb:
            // its remove button (`/api/queue/remove`).
            let _ = state.events_tx.send(ServerEvent::StateUpdated);
            Json(CancelRunResponse {
                status: "ok".to_string(),
            })
            .into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// Stop the text side's runs in `session`, every top-level one but the
/// voice's (`voice`), and drop the cards they asked.
async fn stop_the_text_side(state: &ServerState, session: &str, voice: &str) {
    let runs = state.manager.run_store.list_runs(Some(session));
    let text = runs.iter().filter(|run| {
        run.parent_run_id.is_none() && run.status == crate::engine::agent::AgentRunStatus::Running && run.run_id != voice
    });
    for run in text {
        if let Ok(runs) = state.manager.cancel_run_tree(&run.run_id).await {
            drop_pending_asks(state, &runs).await;
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct RemoveQueuedRequest {
    session_id: String,
    agent_id: String,
    id: String,
}

/// Drop one queued message. Its parked turn finds it gone and never runs.
/// The message and its pictures come back, for an Edit to put in the input.
pub(crate) async fn remove_queued_message(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<RemoveQueuedRequest>,
) -> impl IntoResponse {
    let key = queue_key(&req.session_id, &req.agent_id);
    let removed = {
        let mut guard = state.queued_chats.lock().await;
        let removed = guard.get_mut(&key).and_then(|items| {
            let at = items.iter().position(|item| item.id == req.id)?;
            Some(items.remove(at))
        });
        if guard.get(&key).is_some_and(|items| items.is_empty()) {
            guard.remove(&key);
        }
        removed
    };
    // A Steer it made goes with it (`fold.rs`).
    state.fold.withdraw(&req.id);
    emit_queue_updated(&state, &req.session_id, &req.agent_id).await;
    let Some(item) = removed else {
        return (StatusCode::NOT_FOUND, "That message is no longer waiting.").into_response();
    };
    Json(serde_json::json!({ "status": "ok", "message": item.text, "images": item.images }))
        .into_response()
}

// ---------------------------------------------------------------------------
// Agent CRUD: list/get/upsert/delete agent .md spec files
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct AgentFileQuery {
    project_root: String,
    path: String,
}

#[derive(Deserialize)]
pub(crate) struct UpsertAgentFileRequest {
    project_root: String,
    path: String,
    content: String,
}

#[derive(Deserialize)]
pub(crate) struct DeleteAgentFileRequest {
    project_root: String,
    path: String,
}

#[derive(Serialize)]
struct AgentFileListItem {
    agent_id: String,
    name: String,
    description: String,
    path: String,
}

#[derive(Serialize)]
struct AgentFileResponse {
    path: String,
    content: String,
    valid: bool,
    error: Option<String>,
}

#[derive(Serialize)]
struct AgentFileWriteResponse {
    path: String,
    agent_id: String,
}

fn normalize_agent_md_path(path: &str) -> Result<String, String> {
    let raw = path.trim().replace('\\', "/");
    if raw.is_empty() {
        return Err("path is required".to_string());
    }
    if raw.contains("..") {
        return Err("path must not contain '..'".to_string());
    }
    // Allow ~/... paths for global agents.
    if raw.starts_with("~/") {
        if !raw.to_ascii_lowercase().ends_with(".md") {
            return Err("agent files must end with .md".to_string());
        }
        return Ok(raw);
    }
    if raw.starts_with('/') {
        return Err("path must be a relative markdown path under agents/".to_string());
    }
    let rel = if raw.starts_with("agents/") {
        raw
    } else {
        format!("agents/{}", raw)
    };
    if !rel.to_ascii_lowercase().ends_with(".md") {
        return Err("agent files must end with .md".to_string());
    }
    if !rel
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '/' || c == '-' || c == '_' || c == '.')
    {
        return Err("path contains unsupported characters".to_string());
    }
    let suffix = rel.strip_prefix("agents/").unwrap_or("");
    if suffix.is_empty() || suffix.split('/').any(|seg| seg.is_empty()) {
        return Err("invalid agent markdown path".to_string());
    }
    Ok(rel)
}

/// Resolve an agent path to an absolute filesystem path. Handles both
/// project-relative paths (`agents/coder.md`) and global paths
/// (`~/.linggen/agents/coder.md`). `None` when the path leaves its root
/// (home, or the project): `crate::util::inside` decides.
fn resolve_agent_path(root: &std::path::Path, rel: &str) -> Option<PathBuf> {
    match rel.strip_prefix("~/") {
        Some(rest) => crate::util::inside(&dirs::home_dir()?, rest.as_ref()),
        None => crate::util::inside(root, rel.as_ref()),
    }
}

pub(crate) async fn list_agent_files_api(
    State(state): State<Arc<ServerState>>,
    Query(query): Query<ProjectQuery>,
) -> impl IntoResponse {
    let root = canonical_project_root(&query.project_root);
    match state.manager.list_agent_specs(&root).await {
        Ok(entries) => {
            let home_dir = dirs::home_dir().unwrap_or_default();
            let global_agents_dir = crate::paths::global_agents_dir();
            let items: Vec<AgentFileListItem> = entries
                .into_iter()
                .map(|entry| {
                    // Global agents (`~/.linggen/agents/...`) must be labeled
                    // with the `~/` form so `get_agent_file_api` resolves them
                    // via `resolve_agent_path`'s home branch instead of
                    // prefixing `agents/` and 404-ing. Check global FIRST —
                    // when project_root happens to be HOME, the project-strip
                    // would otherwise win and produce an unresolvable
                    // `.linggen/agents/...` path.
                    let path = if entry.spec_path.starts_with(&global_agents_dir) {
                        if let Ok(rel) = entry.spec_path.strip_prefix(&home_dir) {
                            format!("~/{}", rel.to_string_lossy())
                        } else {
                            entry.spec_path.to_string_lossy().to_string()
                        }
                    } else if let Ok(rel) = entry.spec_path.strip_prefix(&root) {
                        rel.to_string_lossy().to_string()
                    } else if let Ok(rel) = entry.spec_path.strip_prefix(&home_dir) {
                        format!("~/{}", rel.to_string_lossy())
                    } else {
                        entry.spec_path.to_string_lossy().to_string()
                    };
                    AgentFileListItem {
                        agent_id: entry.agent_id,
                        name: entry.spec.name,
                        description: entry.spec.description,
                        path,
                    }
                })
                .collect();
            Json(items).into_response()
        }
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
    }
}

pub(crate) async fn get_agent_file_api(Query(query): Query<AgentFileQuery>) -> impl IntoResponse {
    let root = canonical_project_root(&query.project_root);
    let rel = match normalize_agent_md_path(&query.path) {
        Ok(path) => path,
        Err(err) => return (StatusCode::BAD_REQUEST, err).into_response(),
    };
    let Some(full_path) = resolve_agent_path(&root, &rel) else {
        return (StatusCode::BAD_REQUEST, "path leaves its folder").into_response();
    };
    let content = match std::fs::read_to_string(&full_path) {
        Ok(content) => content,
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };
    let parsed = parse_agent_markdown(&content);
    Json(AgentFileResponse {
        path: rel,
        content,
        valid: parsed.is_ok(),
        error: parsed.err().map(|e| e.to_string()),
    })
    .into_response()
}

pub(crate) async fn upsert_agent_file_api(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<UpsertAgentFileRequest>,
) -> impl IntoResponse {
    let root = canonical_project_root(&req.project_root);
    let rel = match normalize_agent_md_path(&req.path) {
        Ok(path) => path,
        Err(err) => return (StatusCode::BAD_REQUEST, err).into_response(),
    };
    let (spec, _) = match parse_agent_markdown(&req.content) {
        Ok(parsed) => parsed,
        Err(err) => return (StatusCode::BAD_REQUEST, err.to_string()).into_response(),
    };
    let Some(full_path) = resolve_agent_path(&root, &rel) else {
        return (StatusCode::BAD_REQUEST, "path leaves its folder").into_response();
    };
    if let Some(parent) = full_path.parent() {
        if let Err(err) = std::fs::create_dir_all(parent) {
            return (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response();
        }
    }
    if let Err(err) = std::fs::write(&full_path, &req.content) {
        return (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response();
    }
    if let Err(err) = state.manager.invalidate_agent_cache(&root, None).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response();
    }
    let _ = state.events_tx.send(ServerEvent::StateUpdated);
    Json(AgentFileWriteResponse {
        path: rel,
        agent_id: spec.name.trim().to_lowercase(),
    })
    .into_response()
}

pub(crate) async fn delete_agent_file_api(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<DeleteAgentFileRequest>,
) -> impl IntoResponse {
    let root = canonical_project_root(&req.project_root);
    let rel = match normalize_agent_md_path(&req.path) {
        Ok(path) => path,
        Err(err) => return (StatusCode::BAD_REQUEST, err).into_response(),
    };
    let Some(full_path) = resolve_agent_path(&root, &rel) else {
        return (StatusCode::BAD_REQUEST, "path leaves its folder").into_response();
    };
    if !full_path.exists() {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Err(err) = std::fs::remove_file(&full_path) {
        return (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response();
    }
    if let Err(err) = state.manager.invalidate_agent_cache(&root, None).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response();
    }
    let _ = state.events_tx.send(ServerEvent::StateUpdated);
    StatusCode::OK.into_response()
}

/// Reload agents from disk by invalidating the agent cache.
pub(crate) async fn reload_agents(
    State(state): State<Arc<ServerState>>,
    Json(body): Json<serde_json::Value>,
) -> impl IntoResponse {
    let project_root = body.get("project_root").and_then(|v| v.as_str());
    if let Some(root) = project_root {
        let root_buf = std::path::PathBuf::from(root);
        let _ = state.manager.invalidate_agent_cache(&root_buf, None).await;
    }
    state.manager.load_met_declarations().await;
    let _ = state.events_tx.send(ServerEvent::StateUpdated);
    Json(serde_json::json!({ "ok": true })).into_response()
}

/// Cancel any pending AskUser questions for the cancelled runs so
/// the tool unblocks immediately. Dropping the sender causes the
/// oneshot receiver to return Err, which is handled gracefully.
/// Scope by (agent, session) — an agent-only match would nuke the
/// same agent's prompt in an unrelated session; entries without a
/// session fall back to the agent match. Each removal is announced
/// with WidgetResolved: removal alone left the prompt on screen,
/// since only that broadcast dismisses the widget.
pub(crate) async fn drop_pending_asks(
    state: &ServerState,
    runs: &[crate::engine::agent::AgentRunRecord],
) {
    let cancelled_sessions: std::collections::HashSet<(String, String)> = runs
        .iter()
        .map(|r| (r.agent_id.clone(), r.session_id.clone()))
        .collect();
    let cancelled_agents: std::collections::HashSet<String> =
        runs.iter().map(|r| r.agent_id.clone()).collect();
    let mut resolved: Vec<(String, Option<String>)> = Vec::new();
    let mut pending = state.pending_ask_user.lock().await;
    pending.retain(|qid, entry| {
        let hit = match entry.session_id.as_ref() {
            Some(sid) => {
                cancelled_sessions.contains(&(entry.agent_id.clone(), sid.clone()))
            }
            None => cancelled_agents.contains(&entry.agent_id),
        };
        if hit {
            resolved.push((qid.clone(), entry.session_id.clone()));
        }
        !hit
    });
    drop(pending);
    for (widget_id, session_id) in resolved {
        let _ = state.events_tx.send(ServerEvent::WidgetResolved {
            widget_id,
            session_id,
        });
    }
}

#[cfg(test)]
mod path_tests {
    use super::*;

    /// `~//abs/x.md` names a file outside home: it is refused, never read.
    #[tokio::test]
    async fn an_agent_path_never_leaves_its_root() {
        let dir = tempfile::tempdir_in(".").unwrap();
        let outside = dir.path().canonicalize().unwrap().join("outside.md");
        std::fs::write(&outside, "---\nname: x\n---\n").unwrap();
        let query = AgentFileQuery {
            project_root: dir.path().to_string_lossy().into_owned(),
            path: format!("~/{}", outside.display()),
        };
        let status = get_agent_file_api(Query(query)).await.into_response().status();
        assert_ne!(status, StatusCode::OK, "a file outside home was read");
    }
}

#[derive(Deserialize)]
pub(crate) struct SteerRequest {
    id: String,
    /// The caller's person: a message waiting in a day is steered only by
    /// its own person.
    #[serde(default)]
    user_id: Option<String>,
}

/// POST /api/queue/steer — send one queued message into the running turn
/// now: the running turn hands off what it waits on (`fold.rs`). Never while a
/// question is open: the message joins at the step after it is answered.
pub(crate) async fn steer_queued(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<SteerRequest>,
) -> axum::response::Response {
    use crate::server::chat;
    let waits_in = chat::queued_session(&state, &req.id).await;
    if waits_in.is_some_and(|sid| !crate::server::day_session::may_enter(&sid, &crate::server::person::Person::from_wire(req.user_id.as_deref()))) {
        return (StatusCode::FORBIDDEN, "that session is another person's").into_response();
    }
    if chat::question_open_for_queued(&state, &req.id).await {
        return (
            StatusCode::CONFLICT,
            "A question is open: the message joins once it is answered.",
        )
            .into_response();
    }
    match state.fold.steer(&req.id) {
        chat::fold::Steered::Now => {
            chat::mark_steered(&state, &req.id).await;
            Json(serde_json::json!({"status": "ok"})).into_response()
        }
        chat::fold::Steered::Gone => {
            (StatusCode::NOT_FOUND, "That message is no longer waiting.").into_response()
        }
    }
}
