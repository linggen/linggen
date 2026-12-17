//! `agent_run` — the MCP front door's delegation tool (mcp-spec.md).
//!
//! Lets any outside agent (Claude Code, Cursor, Codex via `/mcp`) hand a task
//! to a **local Linggen agent** — one that has this machine's skills, memory,
//! and configured models — and get its final answer back. The capability no
//! generic tool server can copy: it runs *your* agent, not a sandbox.
//!
//! One-shot and headless: a fresh session, the agent loop runs to completion,
//! the final assistant message is returned. Safe by default — the run is
//! non-interactive (no Linggen-side prompt can block an MCP caller who can't
//! see it) and granted Read on the workspace, so the delegate can read,
//! search, use memory, and drive the (separately-gated) browser, but can't
//! silently write files.
//!
//! With `write_dir` the caller opts in to writing: that one folder gets admin
//! (Bash, Write, Edit), every other path stays Read, and the run still never
//! prompts. The caller's own approval of the tool call is the grant — a coding
//! host hands its delegate a worktree and reviews the diff after.
//!
//! An action beyond the grants (never the hardcoded deny floor) is asked of
//! the CALLER: it waits as a permission request on the wait stream and in
//! `agent_status.pending` until `agent_permit` answers it, or counts as
//! denied after [`CALLER_ASK_WAIT`](crate::engine::tool_exec::CALLER_ASK_WAIT).

use crate::state_fs::RowAuthor;
use std::path::PathBuf;
use std::sync::Arc;

use crate::engine::permission::PermissionMode;
use crate::server::ServerState;

#[cfg(test)]
use crate::engine::session_spec::delegate::tool_scope as delegate_tool_scope;
use crate::engine::session_spec::delegate::TOOLS_PARAM;
use crate::engine::session_spec::{Covered, PresetGrants, SessionSpec, Tools};
use crate::engine::turn_place::entrance::{
    LiveState, MaySwitch, ModelStep, Seat, SessionOnTools, SessionTurn,
};

/// The folder a caller may hand a run — as `write_dir` or in a preset grant.
/// The one place that decides it: an existing directory, absolute; never `/`
/// or the home folder itself (a task gets a checkout, not a disk); and never
/// Linggen's own folder, one inside it, or one holding it.
pub(super) fn write_root(dir: &str, own_home: &std::path::Path) -> Result<PathBuf, String> {
    let path = crate::util::resolve_path(std::path::Path::new(dir.trim()));
    if !path.is_absolute() || !path.is_dir() {
        return Err(format!(
            "write_dir must be an existing absolute folder: {dir}"
        ));
    }
    let home = dirs::home_dir().unwrap_or_default();
    if path.parent().is_none() || path == home {
        return Err(format!(
            "write_dir is too wide: {dir} — pass the task's own checkout"
        ));
    }
    let real = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (path_real, own_real) = (real(&path), real(own_home));
    if path_real.starts_with(&own_real) || own_real.starts_with(&path_real) {
        return Err(OWN_FOLDER_REFUSED.into());
    }
    Ok(path)
}

/// What a caller reads when the folder it named is Linggen's own.
pub(super) const OWN_FOLDER_REFUSED: &str = "Linggen's own folder is never granted";

/// Truncate a prompt to a session title.
fn title_from_prompt(prompt: &str) -> String {
    let line = prompt.trim().lines().next().unwrap_or("").trim();
    let mut t: String = line.chars().take(60).collect();
    if line.chars().count() > 60 {
        t.push('…');
    }
    if t.is_empty() {
        "agent_run".to_string()
    } else {
        t
    }
}

/// The workspace root a delegated run operates in — the daemon's launch dir,
/// same convention `list_agents_api` uses as its fallback.
fn workspace_root() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    crate::util::resolve_path(&cwd)
}

/// What the run last said: the reply of its last turn (see [`run_reply`]).
fn final_reply(store: &crate::state_fs::SessionStore, session_id: &str) -> Option<String> {
    let host = store
        .get_session_meta(session_id)
        .ok()
        .flatten()
        .map(|meta| run_host(&meta))
        .unwrap_or_else(|| DEFAULT_HOST.into());
    store
        .get_chat_history(session_id)
        .ok()
        .and_then(|msgs| run_reply(msgs, &host))
}

/// The answer a caller is given once its run is finished: the run's last
/// reply, with what was denied.
fn finished_reply(manager: &crate::engine::agent::AgentManager, session: &str) -> String {
    with_denials(
        session,
        final_reply(manager.global_sessions, session).unwrap_or_else(|| NO_REPLY.to_string()),
    )
}

/// A run opens on a prompt (`user`, or the run's `host` — see [`run_host`])
/// and goes on through every turn the engine opens on its own for it: a
/// background task's end, a restart's continue notice. Its reply is the
/// agent's last message in the last of those turns — a run is not finished
/// before its background work has ended ([`wait_ready`]), so the turn that
/// tells of a task's end is part of it. Tool results are observations;
/// recall and compaction rows are no reply.
fn run_reply(msgs: Vec<crate::state_fs::sessions::ChatMsg>, host: &str) -> Option<String> {
    let mut reply = None;
    for m in msgs {
        if m.is_observation {
            continue;
        }
        match m.author() {
            // A prompt, or a follow-up sent as the run's host (before the
            // host was carried every follow-up was kept as Claude Code's).
            RowAuthor::Person => reply = None,
            RowAuthor::Agent(id) if id == host || id == DEFAULT_HOST => reply = None,
            RowAuthor::System
            | RowAuthor::MemoryRecall
            | RowAuthor::MemoryStart
            | RowAuthor::Compaction
            | RowAuthor::World => {}
            RowAuthor::Agent(_) if m.content.trim().is_empty() => {}
            RowAuthor::Agent(_) => reply = Some(m.content),
        }
    }
    reply
}

/// Run one delegated agent turn. `Ok(text)` is the agent's final reply;
/// `Err(msg)` is a model-readable failure (unknown agent, run error).
pub async fn run(
    state: &Arc<ServerState>,
    agent: Option<&str>,
    prompt: &str,
    write_dir: Option<&str>,
    session: Option<&str>,
    model: Option<&str>,
    permission_mode: Option<&str>,
    host: Option<&str>,
    model_fallback: Option<bool>,
    effort: Option<&str>,
    work: Option<&str>,
    grants: Option<&serde_json::Value>,
    read_origin: crate::engine::permission::ReadOrigin,
) -> Result<String, String> {
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err("agent_run requires a non-empty prompt".to_string());
    }

    validate_options(session, write_dir, model)?;
    let grants = super::mcp_grants::parse(grants)?;
    super::mcp_grants::validate(session, grants.as_ref())?;
    if session.is_some() && permission_mode.is_some() {
        return Err("permission_mode cannot be used with session_id".into());
    }
    if session.is_some() && effort.is_some() {
        return Err("effort cannot be used with session_id".into());
    }
    let mode = permission_mapping(permission_mode, write_dir.is_some())?;
    if let Some(session) = session {
        let meta = session_meta(state, session)?;
        if meta.is_old_claude() {
            return Err(crate::server::old_claude::READ_ONLY.into());
        }
        let agent_id = agent
            .map(str::to_string)
            .or_else(|| meta.agents.first().map(|m| m.id.clone()))
            .unwrap_or_else(|| "ling".into());
        clear_denials(session);
        if let Some(allowed) = model_fallback {
            state
                .manager
                .global_sessions
                .set_model_fallback(session, allowed)
                .map_err(|e| format!("cannot set model_fallback: {e}"))?;
        }
        let turn = super::tasks::tell_from(
            state.clone(),
            session.into(),
            agent_id,
            prompt.into(),
            (run_host(&meta), crate::server::resident::Origin::Person),
        );
        let sid = session.to_string();
        let manager = state.manager.clone();
        let task = tokio::spawn(async move {
            turn.await;
            // A turn that failed (its model above all) is an error to the
            // caller, named as the engine named it — not "no textual reply".
            if let Some(error) = failed_error(&manager, &sid) {
                return Err(format!("agent run failed: {error}"));
            }
            Ok(finished_reply(&manager, &sid))
        });
        return await_run(state, session, task).await;
    }
    let model = if let Some(model) = model {
        let models = state.manager.models.read().await;
        // A delegated run never falls back: a model this machine lacks is
        // refused here, before the run starts. Not `model_choice::resolve`'s
        // answer: `resolve` would give way to a standing model, and the caller
        // asked for this one by name.
        let resolved = crate::engine::model_choice::live(
            &models,
            crate::engine::model_choice::Asker::Owner,
            model,
        )
        .ok();
        // The ids it may name: the manager's chat models (a live-voice row
        // is in none of them).
        let mut ids = models.model_ids();
        ids.sort();
        drop(models);
        Some(validate_model(model, resolved, &ids)?)
    } else {
        None
    };

    let root = workspace_root();
    let write = write_dir
        .map(|dir| write_root(dir, crate::paths::linggen_home()))
        .transpose()?;
    let agent_id = agent
        .map(|a| a.trim().to_lowercase())
        .unwrap_or_else(|| "ling".to_string());

    // Validate the agent up front so an unknown name is a clean error, not a
    // half-created session — and list the real options for the caller.
    let here = state.manager.agent_present_now(&agent_id).await;
    if !here || !state.manager.agent_exists(&root, &agent_id).await {
        let names: Vec<String> = state
            .manager
            .list_agents(&root)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.name)
            .collect();
        return Err(format!(
            "unknown agent '{agent_id}'. Available: {}",
            if names.is_empty() {
                "(none)".into()
            } else {
                names.join(", ")
            }
        ));
    }

    // A session that may not switch models runs on the model its agent is
    // meant to have — not the next one down the chain when that one's sign-in
    // is missing — so the run fails on it, named, and the pin keeps the
    // session's later turns there.
    let model = match model {
        None if !new_session_fallback(model_fallback) => {
            state.manager.intended_model_id(&root, &agent_id).await
        }
        chosen => chosen,
    };
    if let Some(effort) = effort {
        // An unpinned run starts on the agent's default in the run's folder.
        let chosen = match &model {
            Some(model) => Some(model.clone()),
            None => {
                state
                    .manager
                    .agent_model_id(write.as_ref().unwrap_or(&root), &agent_id)
                    .await
            }
        };
        super::api::sessions::check_effort(state, chosen.as_deref(), effort).await?;
    }

    // Fresh, visible session (creator "agent" → shows in the session list with
    // an agent badge). Titled from the prompt.
    let session_id = format!(
        "sess-{}-{}",
        crate::util::now_ts_secs(),
        &uuid::Uuid::new_v4().to_string()[..8]
    );
    let title = title_from_prompt(prompt);
    // A write run lives in its folder; a read run in the workspace.
    let root_str = write
        .as_ref()
        .unwrap_or(&root)
        .to_string_lossy()
        .to_string();
    let store = state.manager.global_sessions;
    let mut meta = delegate_meta(
        &session_id,
        &title,
        &agent_id,
        model.clone(),
        host.unwrap_or(DEFAULT_HOST),
        mode.is_some(),
        model_fallback,
    );
    meta.set_effort(effort.map(str::to_string));
    // A run given a folder to write is a coding session unless its caller
    // says otherwise.
    if let Some(word) = work.or(write.is_some().then_some("code")) {
        crate::engine::session_spec::ask_work(&mut meta, word).map_err(str::to_string)?;
    }
    meta.set_cwd(&root_str);
    if write.is_some() {
        record_write_dir(&mut meta, &root_str);
    }
    // The caller's preset, kept to what its own level allows; what was
    // granted and refused is kept for `agent_status`.
    let sifted =
        grants.map(|asked| super::mcp_grants::sift(&asked, mode, crate::paths::linggen_home()));
    if let Some(sifted) = &sifted {
        meta.params.insert(
            super::mcp_grants::GRANTS_PARAM.into(),
            serde_json::to_string(sifted).unwrap_or_default(),
        );
    }
    if let Err(e) = store.add_session(&meta) {
        return Err(format!("failed to create session: {e}"));
    }

    // Persist the permission posture to the session's permission.json BEFORE
    // the run: the engine's `initialize_loop` reloads permissions from disk at
    // the top of `run_agent_loop`, so any in-memory mutation would be clobbered.
    seed_permissions_with(
        &mut SessionSpec::of(&meta),
        &crate::paths::global_sessions_dir().join(&session_id),
        &root_str,
        permission_mode.is_none() && write.is_none(),
        mode,
        sifted.as_ref(),
    );
    let _ = state
        .events_tx
        .send(crate::server::ServerEvent::SessionCreated {
            session_id: session_id.clone(),
            title,
            creator: "external".into(),
            project: meta.project.clone(),
            project_name: meta.project_name.clone(),
            skill: None,
            mission_id: None,
        });

    // Persist the prompt as the first user turn so the session reads naturally.
    let _ = store.add_chat_message(
        &session_id,
        &crate::state_fs::sessions::ChatMsg {
            run_id: None,
            via: None,
            via_note: None,
            agent_id: agent_id.clone(),
            from_id: "user".to_string(),
            to_id: agent_id.clone(),
            content: prompt.to_string(),
            timestamp: crate::util::now_ts_secs(),
            is_observation: false,
            client_id: None,
            failed: false,
            images: Vec::new(),
            place: None,
            heard: false,
            side: None,
        },
    );

    // The run outlives the call: a caller's tool timeout must not drop it
    // halfway (2026-11-06: a write run died at Claude Code's ~1 min limit
    // and left its session spinning). Wait a while, else hand back where
    // the answer will be.
    clear_denials(&session_id);
    // Reserve the session turn synchronously, before a watcher can observe idle.
    // Keep it through drive, including failures, so no startup gap looks finished.
    let (_, place) = super::chat::helpers::take_turn_place(state.manager.session_turn(&session_id));
    let run_state = state.clone();
    let run_session = session_id.clone();
    let prompt = prompt.to_string();
    let run = tokio::spawn(async move {
        let _turn = place.await;
        drive(
            run_state,
            run_session,
            // The agent stands where it may write: a relative path then lands in
            // the grant (2026-11-06: Write review.json resolved against the
            // daemon's launch dir and was refused).
            write.unwrap_or(root),
            agent_id,
            prompt.to_string(),
            mode.is_some(),
            model,
            read_origin,
        )
        .await
    });
    let reply = await_run(state, &session_id, run).await;
    match &sifted {
        Some(sifted) => reply.map(|text| text + &super::mcp_grants::report_line(sifted)),
        None => reply,
    }
}

/// A new delegated run's `permission.json`, written before any engine.
/// Safe-by-default — non-interactive (a headless MCP delegate has no
/// Linggen-side user to answer a prompt) and Read on the workspace
/// (`workspace_only`), else Read everywhere and `grant` on `root`.
#[cfg(test)]
fn seed_permissions(
    spec: &mut SessionSpec,
    session_dir: &std::path::Path,
    root: &str,
    workspace_only: bool,
    grant: Option<PermissionMode>,
) {
    seed_permissions_with(spec, session_dir, root, workspace_only, grant, None)
}

/// [`seed_permissions`] with the caller's sifted preset: its reads before
/// `root`'s grant, its writes after.
fn seed_permissions_with(
    spec: &mut SessionSpec,
    session_dir: &std::path::Path,
    root: &str,
    workspace_only: bool,
    grant: Option<PermissionMode>,
    preset: Option<&super::mcp_grants::Sifted>,
) {
    let base = crate::engine::permission::SessionPermissions {
        interactive: false,
        // Beyond the grants, ask the caller (agent_permit) — not refuse.
        ask_caller: true,
        ..Default::default()
    };
    let (reads, writes) = preset.map(|p| p.paths(grant)).unwrap_or_default();
    spec.grants = PresetGrants {
        paths: delegate_paths(root, workspace_only, grant, reads, writes),
        covered: Covered::Written,
    };
    spec.seed(base, session_dir);
}

/// A delegate's paths, in the order they are written.
fn delegate_paths(
    root: &str,
    workspace_only: bool,
    grant: Option<PermissionMode>,
    reads: Vec<(String, PermissionMode)>,
    writes: Vec<(String, PermissionMode)>,
) -> Vec<(String, PermissionMode)> {
    if workspace_only {
        let mut paths = vec![(root.to_string(), PermissionMode::Read)];
        paths.extend(reads);
        return paths;
    }
    let mut paths = vec![("*".to_string(), PermissionMode::Read)];
    paths.extend(reads);
    paths.extend(grant.map(|grant| (root.to_string(), grant)));
    paths.extend(writes);
    paths
}

/// How long a call waits for the run before handing back its session.
const WAIT_SECS: u64 = 45;

const NO_REPLY: &str = "(the agent finished without a textual reply)";

/// Wait a while for the run; hand back its session sooner when it asks the
/// caller for a permission (the caller can't answer while blocked here). A
/// reply is the answer only when the run is finished by the one rule
/// ([`wait_ready`]): a turn that ended with background work still running is
/// not an answer — see [`settled`].
async fn await_run(
    state: &Arc<ServerState>,
    session: &str,
    run: tokio::task::JoinHandle<Result<String, String>>,
) -> Result<String, String> {
    let deadline = tokio::time::sleep(std::time::Duration::from_secs(WAIT_SECS));
    tokio::pin!(deadline);
    let mut events = state.events_tx.listen();
    tokio::pin!(run);
    loop {
        if !pending_requests(state, session).await.is_empty() {
            return Ok(still_running(state, session).await);
        }
        tokio::select! {
            done = &mut run => {
                return match done.unwrap_or_else(|e| Err(format!("agent run failed: {e}"))) {
                    Ok(reply) => settled(state, session, reply, deadline).await,
                    failed => failed,
                };
            }
            _ = &mut deadline => return Ok(still_running(state, session).await),
            event = events.recv() => if matches!(event, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                return Ok(still_running(state, session).await);
            },
        }
    }
}

/// A run's turn has ended with `reply`. If its work has ended too, that is
/// the answer. If a background task or subagent still runs, the run is not
/// finished: wait, as the wait stream does (`watch_session`, the same probe
/// and grace), for its end and for the turn that tells of it, and answer
/// with the run's last reply. Past the deadline, or when a permission request
/// comes, the caller is handed the stream instead (`still_running`).
async fn settled(
    state: &Arc<ServerState>,
    session: &str,
    reply: String,
    mut deadline: std::pin::Pin<&mut tokio::time::Sleep>,
) -> Result<String, String> {
    let (_, ready) = probe_session(state, session).await;
    if ready {
        return Ok(reply);
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let watch = watch_session(session, state.events_tx.listen(), tx, WAIT_TIMING, || {
        probe_session(state, session)
    });
    tokio::pin!(watch);
    let mut watching = true;
    loop {
        tokio::select! {
            frame = rx.recv() => return match frame {
                Some(WatchFrame::Finished) => Ok(finished_reply(&state.manager, session)),
                Some(WatchFrame::Permission(_)) | None => Ok(still_running(state, session).await),
            },
            _ = &mut watch, if watching => watching = false,
            _ = &mut deadline => return Ok(still_running(state, session).await),
        }
    }
}

/// Make a delegated run's engine its session's: the spec its record gives
/// (the delegate preset, its kind of work, its caller answering beyond its
/// grants) with the toolset the run was started with. An engine is built
/// unclaimed, so a run that only set its toolset had no kind of work: no
/// work section in its prompt, and never a coding session at the gate.
fn seat_delegate(
    engine: &mut crate::engine::AgentEngine,
    meta: Option<&crate::state_fs::sessions::SessionMeta>,
    write: bool,
) {
    let mut spec = match meta {
        Some(meta) => SessionSpec::of(meta),
        None => engine.session_spec().clone(),
    };
    spec.tools = Tools::Delegate { write };
    engine.respec(|current| *current = spec);
}

/// One headless run in its own task, to completion whether or not anyone
/// still waits for it.
async fn drive(
    state: Arc<ServerState>,
    session_id: String,
    root: PathBuf,
    agent_id: String,
    prompt: String,
    write: bool,
    model: Option<String>,
    read_origin: crate::engine::permission::ReadOrigin,
) -> Result<String, String> {
    let agent = match state
        .manager
        .get_or_create_session_agent(&session_id, &root, &agent_id)
        .await
    {
        Ok(agent) => agent,
        Err(e) => {
            // No run began: the session's outcome says why, as a failed
            // run's would (no model configured, above all).
            let error = format!("failed to create agent '{agent_id}': {e}");
            let why = crate::cannot_run::CannotRun::of_creation_error(&e);
            state
                .manager
                .run_store
                .record_refusal(&session_id, error.clone(), why);
            return Err(error);
        }
    };
    let mut engine = agent.lock().await;
    // A run is a turn of its own: it starts with nothing an earlier turn
    // in the session set, and puts back what it set when it ends. It reads
    // the machine's live state, chooses the model a caller named (a
    // delegated run never switches models, `model_choice::DELEGATED_RUN_MAY_SWITCH`)
    // and applies the session's withheld tools. Its session is bound on the
    // tools, as a continued turn's is (a command past the foreground limit,
    // `run_in_background`), and `seat_delegate` seats it, below.
    // The model a caller named, checked (or chosen by the agent's chain)
    // already; none named asks for none — the agent's default.
    let model_step = ModelStep::Chosen {
        asked: model.as_deref(),
        asked_by: None,
        may_switch: MaySwitch::DelegatedRun,
        place: "agent_run".into(),
    };
    engine
        .open_session_turn(SessionTurn {
            manager: &state.manager,
            session: Some(&session_id),
            settings: Default::default(),
            session_on_tools: SessionOnTools::Bound,
            live_state: LiveState::Read,
            model: model_step,
            seat: Seat::SeatedByTheDoor,
        })
        .await;
    engine.respec(|spec| spec.read_origin = read_origin);

    let run_id = state
        .manager
        .begin_agent_run(
            &root,
            Some(&session_id),
            &agent_id,
            None,
            Some("agent_run".into()),
        )
        .await
        .map_err(|e| format!("failed to begin run: {e}"))?;
    let _life = state.manager.run_life(&run_id);

    // Browser bridge, and the AskUser bridge its permission requests wait
    // on (the AskUser TOOL stays out of its toolset: no person is there).
    engine.tools.set_browser_bridge(state.bridge.clone());
    engine
        .tools
        .set_ask_user_bridge(Arc::new(crate::engine::tools::AskUserBridge {
            events_tx: state.events_tx.clone(),
            pending: state.pending_ask_user.clone(),
            session_id: Some(session_id.clone()),
        }));

    engine.begin_run(crate::engine::turn_place::RunSetup::task(prompt.as_str()));
    engine.set_parent_agent(None);
    engine.set_run_id(Some(run_id.clone()));

    // Restrict the toolset to read / memory / browser. This is the real
    // boundary — the permission.json Read grant stops Write/Edit, and dropping
    // Bash stops the `echo > file` end-run around it. cfg isn't reloaded by
    // initialize_loop, so this sticks. (It also flips the session
    // non-interactive on load, matching the permission.json.)
    let meta = state
        .manager
        .global_sessions
        .get_session_meta(&session_id)
        .ok()
        .flatten();
    seat_delegate(&mut engine, meta.as_ref(), write);

    // Register the turn just as typed chat does, including its terminal event.
    let model_label = engine.model_id.clone();
    let result = with_turn_status(
        async {
            state
                .send_agent_status(
                    agent_id.clone(),
                    crate::server::AgentStatusKind::ModelLoading,
                    Some(format!("Loading model: {model_label}")),
                    None,
                    Some(session_id.clone()),
                )
                .await;
            let _ = state
                .events_tx
                .send(crate::server::ServerEvent::StateUpdated);
        },
        async {
            let search =
                crate::mcp_client::qualify(crate::mcp_client::BUILTIN_MEMORY, "memory_search");
            if !engine.is_withheld(&search) {
                crate::server::chat::recall_into_thread(
                    &state,
                    &agent_id,
                    &prompt,
                    Some(&session_id),
                    &mut engine,
                )
                .await;
            }
            let result = engine.run_agent_loop(Some(&session_id)).await;
            let (status, error) = match &result {
                Ok(_) => (crate::engine::agent::AgentRunStatus::Completed, None),
                Err(e) => (
                    crate::engine::agent::AgentRunStatus::Failed,
                    Some(e.to_string()),
                ),
            };
            // The session tells a failure as a chat turn's does, before the
            // turn closes.
            let shown = result
                .as_ref()
                .err()
                .and_then(crate::server::chat::helpers::turn_error_row);
            if let Some(shown) = shown {
                crate::server::chat::helpers::persist_and_emit_message(
                    &state.manager,
                    &state.events_tx,
                    &root,
                    &agent_id,
                    &agent_id,
                    "user",
                    &shown,
                    Some(&session_id),
                    false,
                    Some(&run_id),
                )
                .await;
            }
            let _ = state.manager.finish_agent_run(&run_id, status, error).await;
            result
        },
        || {
            crate::server::chat::close_turn(
                &state,
                agent_id.clone(),
                Some(session_id.clone()),
                Some(run_id.clone()),
            )
        },
    )
    .await;
    engine.set_run_id(None);
    engine.end_turn();
    // The brief first in the thread a continued turn (`agent_run(session_id)`)
    // reads; a run that failed left its reading after it
    // (`AgentEngine::keep_unfinished_work`).
    crate::server::chat::thread::seed_task(&mut engine, &prompt);
    drop(engine);

    let _ = state
        .events_tx
        .send(crate::server::ServerEvent::StateUpdated);
    match result {
        Ok(_) => Ok(finished_reply(&state.manager, &session_id)),
        Err(e) => {
            let model = state
                .manager
                .run_store
                .outcome(&session_id)
                .and_then(|o| o.model);
            Err(format!(
                "agent run failed: {}",
                naming_model(e.to_string(), model.as_deref())
            ))
        }
    }
}

/// The session param that keeps the host that started a run.
const HOST_PARAM: &str = "host";

/// The host a run is recorded as started by when its caller names none.
const DEFAULT_HOST: &str = "claude-code";

/// The host that started a run (kept in its session as `host`), which its
/// follow-up turns are sent as: [`DEFAULT_HOST`] for a run kept before the
/// host was. Every reader of the run's host asks this.
fn run_host(meta: &crate::state_fs::sessions::SessionMeta) -> String {
    meta.params
        .get(HOST_PARAM)
        .map(String::as_str)
        .filter(|h| names_an_outside_caller(meta, h))
        .unwrap_or(DEFAULT_HOST)
        .to_string()
}

/// Whether `host` can stand as a follow-up's sender: an agent-kind name
/// (not a person, the engine or one of its own rows) that is no member of
/// the session — the caller names it, so it is checked.
fn names_an_outside_caller(meta: &crate::state_fs::sessions::SessionMeta, host: &str) -> bool {
    !host.is_empty()
        && RowAuthor::of(host).agent().is_some()
        && !meta.agents.iter().any(|member| member.id == host)
}

/// The session record of a new delegated run: titled from the prompt, made by
/// an `external` host, its model pinned, its toolset kept for follow-ups, and
/// its model-fallback switch off unless the caller asked for it.
fn delegate_meta(
    id: &str,
    title: &str,
    agent_id: &str,
    model: Option<String>,
    host: &str,
    write: bool,
    model_fallback: Option<bool>,
) -> crate::state_fs::sessions::SessionMeta {
    let mut meta = crate::state_fs::sessions::SessionMeta {
        work: None,
        runtime: Default::default(),
        parent_session_id: None,
        id: id.to_string(),
        title: title.to_string(),
        created_at: crate::util::now_ts_secs(),
        updated_at: 0,
        skill: None,
        creator: "external".into(),
        cwd: String::new(),
        project: None,
        project_name: None,
        mission_id: None,
        agents: vec![crate::state_fs::sessions::SessionMember::new(agent_id)],
        legacy: Default::default(),
        user_id: None,
        // Stamped by the store as the session is made.
        mac_account: None,
        compact_threshold: None,
        compact_focus: None,
        title_locked: true,
        withheld_tools: Vec::new(),
        // A delegated run that cannot use its model ends there, named, for the
        // calling agent to decide — unless the caller opts back in.
        model_fallback: Some(new_session_fallback(model_fallback)),
        effort: None,
        talk_mode: None,
        params: Default::default(),
    };
    meta.params.insert(HOST_PARAM.into(), host.into());
    // The delegate's toolset, so a continued session keeps it: an engine
    // rebuilt for the session is given it at its birth
    // (`AgentManager::get_or_create_session_agent`).
    meta.params.insert(
        TOOLS_PARAM.into(),
        crate::engine::session_spec::delegate::toolset_param(write).into(),
    );
    meta.set_member_model(agent_id, model);
    meta
}

/// A new delegated session's model-fallback switch: off unless the caller
/// asked for it.
fn new_session_fallback(requested: Option<bool>) -> bool {
    requested.unwrap_or(false)
}

/// An error as the caller reads it, with the model that failed named: a
/// switching-off failure already names it; a sign-in refusal or a bad request
/// may not. The chat's own markers (`AUTH_REQUIRED:` …) stay in the text.
fn naming_model(error: String, model: Option<&str>) -> String {
    match model {
        Some(m) if !error.contains(m) => format!("model '{m}' failed: {error}"),
        _ => error,
    }
}

/// The error that ended the session's latest run, when it failed.
fn failed_error(manager: &crate::engine::agent::AgentManager, session: &str) -> Option<String> {
    let outcome = manager.run_store.outcome(session)?;
    (outcome.status == crate::engine::agent::AgentRunStatus::Failed).then(|| {
        naming_model(
            outcome.error.unwrap_or_else(|| "the run failed".into()),
            outcome.model.as_deref(),
        )
    })
}

/// Open and close the UI turn around every outcome of the driven loop.
async fn with_turn_status<T, F: std::future::Future<Output = ()>>(
    start: impl std::future::Future<Output = ()>,
    run: impl std::future::Future<Output = T>,
    close: impl FnOnce() -> F,
) -> T {
    start.await;
    let result = run.await;
    close().await;
    result
}

/// What a caller gets while the run goes on: where to watch, and any
/// permission requests already waiting on it.
async fn still_running(state: &Arc<ServerState>, session: &str) -> String {
    let mut text = still_running_text(state.port, session);
    let pending = pending_requests(state, session).await;
    if !pending.is_empty() {
        text.push_str(&format!(
            "\nWaiting for permission: {}",
            serde_json::Value::Array(pending)
        ));
    }
    text
}

fn still_running_text(port: u16, session: &str) -> String {
    format!(
        "Still running in the background in Linggen session {session}. Don't poll: \
        watch ws://127.0.0.1:{port}/api/agent/wait?session_id={session} with a background \
        watcher. It sends {{\"type\":\"permission_request\"}} (answer with agent_permit) and \
        {{\"type\":\"finished\"}} (read reply there: the run's last turn). Start a new watch for every agent_run, including continued sessions. If it closes or expires without finished, call agent_status (op=session) once; if that still says running, start a new watch. Never poll."
    )
}

fn validate_options(
    session: Option<&str>,
    write: Option<&str>,
    model: Option<&str>,
) -> Result<(), String> {
    if session.is_some() && write.is_some() {
        return Err("write_dir cannot be used with session_id".into());
    }
    if session.is_some() && model.is_some() {
        return Err("model cannot be used with session_id".into());
    }
    Ok(())
}

fn validate_model(model: &str, resolved: Option<String>, ids: &[String]) -> Result<String, String> {
    resolved.ok_or_else(|| format!("unknown model '{model}'. Available: {}", ids.join(", ")))
}

/// A delegated run's session. The day's session is none: a host neither
/// reads nor continues it (`server::day_session`) — delegated runs keep
/// sessions of their own.
fn session_meta(
    state: &ServerState,
    session: &str,
) -> Result<crate::state_fs::sessions::SessionMeta, String> {
    if crate::state_fs::day_session::is_day_session(session) {
        return Err(format!(
            "'{session}' is the day's session, not a delegated run"
        ));
    }
    // A host acts as this Mac's own use: a run of another account here is
    // unknown to it (`day_session::may_enter`).
    if !crate::server::day_session::may_enter(session, &crate::server::person::owner()) {
        return require_session(session, None);
    }
    let meta = state
        .manager
        .global_sessions
        .get_session_meta(session)
        .map_err(|e| format!("cannot read session: {e}"))?;
    require_session(session, meta)
}

fn require_session<T>(session: &str, meta: Option<T>) -> Result<T, String> {
    meta.ok_or_else(|| format!("unknown session '{session}'"))
}

pub async fn status(state: &Arc<ServerState>, session: &str) -> Result<String, String> {
    let meta = session_meta(state, session)?;
    let grants = meta
        .params
        .get(super::mcp_grants::GRANTS_PARAM)
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok());
    let work = super::api::sessions::session_running_work(state, session).await;
    let last = last_run(&state.manager, session);
    // Running until the run is finished by the one rule: a turn that ended
    // with a task still running is running, and has no answer yet.
    let finished = wait_ready(&work, state.manager.has_pending_turn(session));
    let reply = finished
        .then(|| final_reply(state.manager.global_sessions, session))
        .flatten();
    let mut out = serde_json::json!({"running": !finished, "tasks": work.tasks,
        "subagents": work.subagents, "pending": pending_requests(state, session).await,
        "denied": denials(session), "reply": reply, "followup": RETIRED_FOLLOWUP,
        "status": last.status, "error": last.error, "model": last.model, "effort": meta.effort,
        "cannot_run": last.cannot_run_fact()});
    // A run made with preset grants: what was granted and refused.
    if let Some(grants) = grants {
        out["grants"] = grants;
    }
    // What the session cost: the answer the chat's top bar gives.
    let cost = serde_json::to_value(super::session_cost::of(state, session)).unwrap_or_default();
    if let serde_json::Value::Object(fields) = cost {
        out.as_object_mut().expect("an object").extend(fields);
    }
    Ok(out.to_string())
}

/// The permission requests `session` is waiting on, for its caller.
async fn pending_requests(state: &ServerState, session: &str) -> Vec<serde_json::Value> {
    caller_requests(&*state.pending_ask_user.lock().await, session)
}

fn caller_requests(
    pending: &std::collections::HashMap<String, crate::engine::tools::PendingAskUser>,
    session: &str,
) -> Vec<serde_json::Value> {
    let mut rows: Vec<_> = pending
        .iter()
        .filter(|(_, entry)| entry.session_id.as_deref() == Some(session))
        .filter_map(|(id, entry)| Some(request_json(id, entry.caller_request.as_ref()?)))
        .collect();
    rows.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    rows
}

fn request_json(
    id: &str,
    request: &crate::engine::tools::CallerPermissionRequest,
) -> serde_json::Value {
    let mut row = serde_json::to_value(request).unwrap_or_default();
    row["id"] = id.into();
    row
}

/// `agent_permit`: answer one permission request of an `agent_run`
/// session. Only that session's own caller requests are answerable here —
/// never a person's prompt in another chat.
pub async fn permit(
    state: &Arc<ServerState>,
    session: &str,
    request_id: &str,
    decision: &str,
    scope: Option<&str>,
) -> Result<String, String> {
    session_meta(state, session)?;
    let session_dir = crate::paths::global_sessions_dir().join(session);
    if !crate::engine::permission::SessionPermissions::load(&session_dir).ask_caller {
        return Err(format!(
            "session '{session}' does not ask its caller for permissions"
        ));
    }
    let label = answer_request(
        (&state.pending_ask_user, &state.events_tx),
        session,
        request_id,
        decision,
        scope,
    )
    .await?;
    Ok(
        serde_json::json!({"request_id": request_id, "decision": decision, "answer": label})
            .to_string(),
    )
}

/// Answer the request with the decision's option (`chat::answer_card`).
async fn answer_request(
    cards: (
        &tokio::sync::Mutex<
            std::collections::HashMap<String, crate::engine::tools::PendingAskUser>,
        >,
        &crate::engine::event_bus::EventBus,
    ),
    session: &str,
    request_id: &str,
    decision: &str,
    scope: Option<&str>,
) -> Result<String, String> {
    let mut chosen = String::new();
    let choose = |entry: &crate::engine::tools::PendingAskUser| {
        let label = decision_label(entry, session, decision, scope)?;
        chosen = label.clone();
        Ok(vec![crate::engine::tools::AskUserAnswer {
            question_index: 0,
            selected: vec![label],
            custom_text: None,
        }])
    };
    use crate::engine::tool_exec::{answer_card, NotAnswered};
    match answer_card(cards, request_id, choose).await {
        Ok(()) => Ok(chosen),
        Err(NotAnswered::Unknown) => Err(unknown_request(request_id)),
        Err(NotAnswered::Refused(why)) => Err(why),
        Err(NotAnswered::Expired) => Err(format!("request '{request_id}' already expired")),
    }
}

fn unknown_request(request_id: &str) -> String {
    format!("unknown permission request '{request_id}' (answered, expired, or not this session's)")
}

/// The offered option a decision selects. `allow_session` grants the target
/// (`scope: path`) or its folder (`scope: dir`, the default when grantable)
/// at the requested level — never a session-wide grant.
fn decision_label(
    entry: &crate::engine::tools::PendingAskUser,
    session: &str,
    decision: &str,
    scope: Option<&str>,
) -> Result<String, String> {
    use crate::engine::permission::{grant_at_label, ALLOW};
    let request = entry
        .caller_request
        .as_ref()
        .filter(|_| entry.session_id.as_deref() == Some(session))
        .ok_or_else(|| "this request is not this session's to answer".to_string())?;
    if request.outward && decision == "allow_session" {
        return Err(
            "this command's effect leaves the machine: answer allow_once or deny".to_string(),
        );
    }
    let label = match (decision, scope) {
        ("allow_once", _) => ALLOW.to_string(),
        ("deny", _) => "Deny".to_string(),
        ("allow_session", Some("path")) => grant_at_label(&request.level, &request.path),
        ("allow_session", Some("dir")) => grant_at_label(
            &request.level,
            request
                .dir
                .as_deref()
                .ok_or("this target's folder cannot be granted; use scope \"path\"")?,
        ),
        ("allow_session", None) => grant_at_label(
            &request.level,
            request.dir.as_deref().unwrap_or(&request.path),
        ),
        ("allow_session", Some(other)) => {
            return Err(format!("unknown scope '{other}': use path or dir"))
        }
        (other, _) => {
            return Err(format!(
                "unknown decision '{other}': use allow_once, allow_session or deny"
            ))
        }
    };
    let offered = entry
        .questions
        .first()
        .is_some_and(|q| q.options.iter().any(|o| o.label == label));
    if !offered {
        return Err(format!("'{label}' was not offered for this request"));
    }
    Ok(label)
}

fn denials(session: &str) -> Vec<crate::engine::tool_exec::DeniedAction> {
    crate::engine::tool_exec::DENIALS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(session)
}
fn clear_denials(session: &str) {
    crate::engine::tool_exec::DENIALS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear(session);
}
fn with_denials(session: &str, mut reply: String) -> String {
    let rows = denials(session);
    if !rows.is_empty() {
        reply.push_str("\n\nDenied:");
        for row in rows {
            reply.push_str(&format!(
                "\n- {} {} ({}): {}",
                row.tool, row.summary, row.mode, row.reason
            ));
        }
    }
    reply
}

/// The one rule for "this run is finished for its caller": its turn has
/// ended, its own background work (shells, subagents) has ended, and no turn
/// waits to run — the turn that tells of a task's end is part of the run.
/// `await_run` (through `settled`), the wait stream, `agent_status` and
/// `close` all ask it; `a_runs_end_is_decided_in_wait_ready_alone` fails when
/// a second reading of the running turn appears.
fn wait_ready(work: &super::api::sessions::RunningWork, pending_turn: bool) -> bool {
    !work.turn && work.tasks == 0 && work.subagents == 0 && !pending_turn
}

/// What the session waits on for its caller now: the permission requests
/// open, and whether the run is finished ([`wait_ready`]).
async fn probe_session(state: &ServerState, session: &str) -> (Vec<serde_json::Value>, bool) {
    let pending = pending_requests(state, session).await;
    let work = super::api::sessions::session_running_work(state, session).await;
    (
        pending,
        wait_ready(&work, state.manager.has_pending_turn(session)),
    )
}

#[derive(serde::Deserialize)]
pub(crate) struct WaitQuery {
    session_id: String,
}

pub(crate) async fn wait_socket(
    axum::extract::State(state): axum::extract::State<Arc<ServerState>>,
    axum::extract::Query(query): axum::extract::Query<WaitQuery>,
    headers: axum::http::HeaderMap,
    ws: axum::extract::ws::WebSocketUpgrade,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if headers.get(axum::http::header::ORIGIN).is_some_and(|v| {
        !v.to_str()
            .map(super::loopback_guard::origin_is_loopback_page)
            .unwrap_or(false)
    }) {
        return (axum::http::StatusCode::FORBIDDEN, "origin not allowed").into_response();
    }
    if session_meta(&state, &query.session_id).is_err() {
        return (axum::http::StatusCode::NOT_FOUND, "unknown session").into_response();
    }
    let events = state.events_tx.listen();
    ws.on_upgrade(move |mut socket| async move {
        let session = query.session_id.as_str();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let watch = watch_session(session, events, tx, WAIT_TIMING, || probe_session(&state, session));
        tokio::pin!(watch);
        let mut watching = true;
        let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + std::time::Duration::from_secs(20), std::time::Duration::from_secs(20));
        loop {
            tokio::select! {
                biased;
                frame = rx.recv() => match frame {
                    Some(WatchFrame::Permission(frame)) => if socket.send(axum::extract::ws::Message::Text(frame.to_string().into())).await.is_err() { break; },
                    Some(WatchFrame::Finished) => {
                        let frame = finished_frame(session, last_run(&state.manager, session), final_reply(state.manager.global_sessions, session), denials(session));
                        let _ = socket.send(axum::extract::ws::Message::Text(frame.to_string().into())).await;
                        let _ = socket.send(axum::extract::ws::Message::Close(None)).await;
                        break;
                    }
                    None => break,
                },
                _ = &mut watch, if watching => watching = false,
                _ = ping.tick() => if socket.send(axum::extract::ws::Message::Ping(Default::default())).await.is_err() { break; },
                incoming = socket.recv() => if incoming.is_none() || matches!(incoming, Some(Err(_)) | Some(Ok(axum::extract::ws::Message::Close(_)))) { break; },
            }
        }
    })
}

struct WaitTiming {
    tick: std::time::Duration,
    grace: std::time::Duration,
    resend: std::time::Duration,
}

/// How the wait stream, and a call that waits for a run's work, watch it.
const WAIT_TIMING: WaitTiming = WaitTiming {
    tick: std::time::Duration::from_secs(2),
    grace: std::time::Duration::from_secs(2),
    resend: std::time::Duration::from_secs(60),
};

enum WatchFrame {
    Permission(serde_json::Value),
    Finished,
}

/// Probe on broadcasts and on a timer: completion requires continuous observed
/// idleness, so a short gap before a background follow-up is not terminal.
async fn watch_session<E, P, F>(
    session: &str,
    mut events: tokio::sync::broadcast::Receiver<E>,
    sink: tokio::sync::mpsc::UnboundedSender<WatchFrame>,
    timing: WaitTiming,
    mut probe: P,
) where
    E: Clone,
    P: FnMut() -> F,
    F: std::future::Future<Output = (Vec<serde_json::Value>, bool)>,
{
    let mut told = std::collections::HashMap::new();
    let mut ready_since = None;
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + timing.tick, timing.tick);
    loop {
        let (pending, ready) = probe().await;
        let now = tokio::time::Instant::now();
        for frame in new_requests(&pending, &mut told, session, now, timing.resend) {
            if sink.send(WatchFrame::Permission(frame)).is_err() {
                return;
            }
        }
        if ready {
            let since = ready_since.get_or_insert(now);
            if now.duration_since(*since) >= timing.grace {
                let _ = sink.send(WatchFrame::Finished);
                return;
            }
        } else {
            ready_since = None;
        }
        tokio::select! {
            _ = tick.tick() => {},
            event = events.recv() => if matches!(event, Err(tokio::sync::broadcast::error::RecvError::Closed)) { return; },
            _ = sink.closed() => return,
        }
    }
}

/// Stream event types a watcher matches on.
const PERMISSION_REQUEST_EVENT: &str = "permission_request";
const FINISHED_EVENT: &str = "finished";

/// `permission_request` frames for requests not told yet.
fn new_requests(
    pending: &[serde_json::Value],
    told: &mut std::collections::HashMap<String, tokio::time::Instant>,
    session: &str,
    now: tokio::time::Instant,
    interval: std::time::Duration,
) -> Vec<serde_json::Value> {
    told.retain(|id, _| pending.iter().any(|row| row["id"].as_str() == Some(id)));
    pending
        .iter()
        .filter(|row| row["id"].as_str().is_some_and(|id| {
            if told.get(id).is_some_and(|last| now.duration_since(*last) < interval) { return false; }
            told.insert(id.to_string(), now);
            true
        }))
        .map(|row| serde_json::json!({"type": PERMISSION_REQUEST_EVENT, "session_id": session, "request": row}))
        .collect()
}

/// What the `followup` field of `finished` and `agent_status` holds: nothing.
/// The turn the engine opens for a task's end is part of the run, so its
/// reply is `reply` (the run's last); the name stays for callers that read it.
const RETIRED_FOLLOWUP: Option<String> = None;

/// The stream's last frame: how the work ended, the run's last reply,
/// what was denied, the last model, and the error if the run failed.
fn finished_frame(
    session: &str,
    last: LastRun,
    reply: Option<String>,
    denied: Vec<crate::engine::tool_exec::DeniedAction>,
) -> serde_json::Value {
    serde_json::json!({"type": FINISHED_EVENT, "session_id": session, "status": last.status,
        "reply": reply, "followup": RETIRED_FOLLOWUP, "denied": denied,
        "error": last.error, "model": last.model, "cannot_run": last.cannot_run_fact()})
}

/// How the session's latest top-level run ended or stands.
#[derive(Debug, PartialEq, Eq)]
struct LastRun {
    /// `running`, `completed`, `failed` or `cancelled` — `completed` when no
    /// run is on record (an idle session, or one from before a restart).
    status: &'static str,
    /// Why a failed run failed.
    error: Option<String>,
    /// The model that answered the run's last model call (or failed it) —
    /// not the one asked for, when a fallback was allowed and happened.
    model: Option<String>,
    /// Why a failed run could not go on, typed where it failed.
    cannot_run: Option<crate::cannot_run::CannotRun>,
    /// Its session's engine holds the failed run's work.
    work_kept: bool,
}

impl LastRun {
    /// The reason as the caller reads it: `{reason, model, resets_at,
    /// resets_in_secs, line, work_kept}`, or null.
    fn cannot_run_fact(&self) -> serde_json::Value {
        self.cannot_run
            .as_ref()
            .map_or(serde_json::Value::Null, |why| why.run_fact(self.work_kept))
    }
}

fn last_run(manager: &crate::engine::agent::AgentManager, session: &str) -> LastRun {
    use crate::engine::agent::AgentRunStatus;
    let store = &manager.run_store;
    let runs = store.list_runs(Some(session));
    let running = runs
        .iter()
        .filter(|r| r.parent_run_id.is_none() && r.status == AgentRunStatus::Running)
        .max_by_key(|r| r.started_at);
    if let Some(run) = running {
        return LastRun {
            status: "running",
            error: None,
            model: run.model.clone(),
            cannot_run: None,
            work_kept: false,
        };
    }
    match store.outcome(session) {
        Some(o) => LastRun {
            status: match o.status {
                AgentRunStatus::Failed => "failed",
                AgentRunStatus::Cancelled => "cancelled",
                AgentRunStatus::Running => "running",
                AgentRunStatus::Completed => "completed",
            },
            error: o.error.map(|e| naming_model(e, o.model.as_deref())),
            model: o.model,
            cannot_run: o.cannot_run,
            work_kept: o.work_kept,
        },
        None => LastRun {
            status: "completed",
            error: None,
            model: None,
            cannot_run: None,
            work_kept: false,
        },
    }
}

#[cfg(test)]
mod wait_ready_tests {
    use super::*;
    use crate::server::api::sessions::RunningWork;
    #[test]
    fn wait_ready_requires_all_work_to_finish() {
        assert!(wait_ready(&RunningWork::default(), false));
        assert!(!wait_ready(&RunningWork::default(), true));
        assert!(!wait_ready(
            &RunningWork {
                turn: true,
                ..Default::default()
            },
            false
        ));
        assert!(!wait_ready(
            &RunningWork {
                tasks: 1,
                ..Default::default()
            },
            false
        ));
        assert!(!wait_ready(
            &RunningWork {
                subagents: 1,
                ..Default::default()
            },
            false
        ));
    }

    #[tokio::test]
    async fn reserved_turn_stays_busy_until_released() {
        let manager = super::permit_tests::manager();
        let (_, place) =
            crate::server::chat::helpers::take_turn_place(manager.session_turn("reserved"));
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert!(!wait_ready(
            &RunningWork::default(),
            manager.has_pending_turn("reserved")
        ));
        drop(place);
        assert!(wait_ready(
            &RunningWork::default(),
            manager.has_pending_turn("reserved")
        ));
    }

    fn watcher(
        ready: Arc<std::sync::atomic::AtomicBool>,
        pending: Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
        manager: Option<Arc<crate::engine::agent::AgentManager>>,
    ) -> (
        tokio::sync::broadcast::Sender<()>,
        tokio::sync::mpsc::UnboundedReceiver<WatchFrame>,
        tokio::task::JoinHandle<()>,
    ) {
        let (events, rx) = tokio::sync::broadcast::channel(8);
        let (tx, frames) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            watch_session(
                "reserved",
                rx,
                tx,
                WaitTiming {
                    tick: std::time::Duration::from_millis(20),
                    grace: std::time::Duration::from_millis(40),
                    resend: std::time::Duration::from_millis(60),
                },
                || {
                    let rows = pending.lock().unwrap().clone();
                    let idle = ready.load(std::sync::atomic::Ordering::SeqCst)
                        && !manager
                            .as_ref()
                            .is_some_and(|m| m.has_pending_turn("reserved"));
                    async move { (rows, idle) }
                },
            )
            .await;
        });
        (events, frames, task)
    }

    #[tokio::test]
    async fn idle_without_broadcast_finishes_once() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let ready = Arc::new(AtomicBool::new(false));
        let (_events, mut frames, task) = watcher(ready.clone(), Default::default(), None);
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        ready.store(true, Ordering::SeqCst);
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_millis(180), frames.recv())
                .await
                .unwrap(),
            Some(WatchFrame::Finished)
        ));
        task.await.unwrap();
        assert!(frames.recv().await.is_none());
    }

    /// A watch whose caller went away before the run ended sends no
    /// finished frame and stops; the caller's next watch on the same
    /// session — after agent_status said it still runs — gets the one
    /// finished frame when the work ends. The answer that hands out the
    /// watch says exactly that.
    #[tokio::test]
    async fn a_watch_closed_early_says_nothing_and_the_next_watch_finishes() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let ready = Arc::new(AtomicBool::new(false));
        let (_first_events, first, first_task) = watcher(ready.clone(), Default::default(), None);
        drop(first);
        tokio::time::timeout(std::time::Duration::from_millis(300), first_task)
            .await
            .expect("a watch with no caller stops")
            .unwrap();
        let (_events, mut frames, task) = watcher(ready.clone(), Default::default(), None);
        ready.store(true, Ordering::SeqCst);
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_millis(300), frames.recv())
                .await
                .unwrap(),
            Some(WatchFrame::Finished)
        ));
        task.await.unwrap();
        let told = still_running_text(9527, "s1");
        assert!(
            told.contains("call agent_status (op=session) once"),
            "{told}"
        );
        assert!(
            told.contains("start a new watch") && told.contains("Never poll"),
            "{told}"
        );
    }

    #[tokio::test]
    async fn transient_idle_resets_grace() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let ready = Arc::new(AtomicBool::new(true));
        let (events, mut frames, task) = watcher(ready.clone(), Default::default(), None);
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        ready.store(false, Ordering::SeqCst);
        events.send(()).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(90)).await;
        assert!(frames.try_recv().is_err());
        task.abort();
    }

    #[tokio::test]
    async fn pending_before_watch_repeats_until_answered() {
        let rows = Arc::new(std::sync::Mutex::new(vec![serde_json::json!({"id":"r1"})]));
        let (events, mut frames, task) = watcher(
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            rows.clone(),
            None,
        );
        for _ in 0..2 {
            let frame = tokio::time::timeout(std::time::Duration::from_millis(200), frames.recv())
                .await
                .unwrap();
            assert!(
                matches!(frame, Some(WatchFrame::Permission(value)) if value["request"]["id"] == "r1")
            );
        }
        rows.lock().unwrap().clear();
        events.send(()).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(frames.try_recv().is_err());
        task.abort();
    }

    #[tokio::test]
    async fn registered_unstarted_turn_never_finishes() {
        let manager = super::permit_tests::manager();
        let (_, place) =
            crate::server::chat::helpers::take_turn_place(manager.session_turn("reserved"));
        let (_events, mut frames, task) = watcher(
            Arc::new(std::sync::atomic::AtomicBool::new(true)),
            Default::default(),
            Some(manager),
        );
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        assert!(frames.try_recv().is_err());
        drop(place);
        task.abort();
    }

    fn row(from: &str, content: &str, observation: bool) -> crate::state_fs::sessions::ChatMsg {
        crate::state_fs::sessions::ChatMsg {
            agent_id: "ling".into(),
            from_id: from.into(),
            to_id: "ling".into(),
            content: content.into(),
            timestamp: 0,
            is_observation: observation,
            client_id: None,
            failed: false,
            via: None,
            via_note: None,
            images: vec![],
            run_id: None,
            place: None,
            heard: false,
            side: None,
        }
    }

    /// A follow-up turn is sent as the host that started the run, whoever
    /// that was; a run kept before its host was named reads as Claude Code.
    #[test]
    fn a_follow_up_is_sent_as_the_host_that_started_the_run() {
        let codex = delegate_meta("s", "t", "ling", None, "codex", false, None);
        assert_eq!(run_host(&codex), "codex");
        let mut old = delegate_meta("s", "t", "ling", None, "codex", false, None);
        old.params.remove(HOST_PARAM);
        assert_eq!(run_host(&old), "claude-code");
    }

    /// The default host is named once in this file's own code: a second
    /// `"claude-code"` outside the tests (a follow-up sent under a fixed
    /// name again) fails here.
    #[test]
    fn the_default_host_is_named_once() {
        let text = include_str!("mcp_agent.rs");
        let mut code = String::new();
        let mut rest = text;
        while let Some(at) = rest.find("#[cfg(test)]\nmod ") {
            code.push_str(&rest[..at]);
            let body = &rest[at..];
            // Braces written as escapes, so this scan does not unbalance
            // other scans of this file.
            let (open_brace, close_brace) = ('\u{7b}', '\u{7d}');
            let open = body.find(open_brace).unwrap();
            let mut depth = 0;
            let mut end = body.len();
            for (i, c) in body[open..].char_indices() {
                match c {
                    c if c == open_brace => depth += 1,
                    c if c == close_brace => depth -= 1,
                    _ => {}
                }
                if depth == 0 {
                    end = open + i + 1;
                    break;
                }
            }
            rest = &body[end..];
        }
        code.push_str(rest);
        let name = concat!("\"claude", "-code\"");
        assert_eq!(code.matches(name).count(), 1, "ask run_host / DEFAULT_HOST");
    }

    /// A host name that is not an outside caller's — a person, the engine,
    /// one of its own kinds of row, or an agent of the session — is never a
    /// follow-up's sender: such a run reads as started by the default host.
    #[test]
    fn a_host_that_names_no_outside_caller_is_not_a_sender() {
        for host in [
            "user",
            "system",
            "compaction",
            "world",
            "memory-recall",
            "ling",
        ] {
            let meta = delegate_meta("s", "t", "ling", None, host, false, None);
            assert_eq!(run_host(&meta), DEFAULT_HOST, "{host}");
        }
    }

    /// A Codex run's follow-up prompt opens the caller's turn: the reply is
    /// the agent's answer to it, not an earlier one.
    #[test]
    fn a_follow_up_from_the_runs_host_opens_its_turn() {
        let reply = run_reply(
            vec![
                row("user", "fix it", false),
                row("ling", "Fixed.", false),
                row("codex", "and the test", false),
                row("ling", "Added.", false),
            ],
            "codex",
        );
        assert_eq!(reply.as_deref(), Some("Added."));
    }

    #[test]
    fn final_reply_skips_system_notice() {
        let messages = vec![
            row("ling", "agent answer", false),
            row("system", "Background task sh-1 ended: failed", false),
        ];
        assert_eq!(
            run_reply(messages, DEFAULT_HOST).as_deref(),
            Some("agent answer")
        );
    }

    /// The frame carries the run's last reply — the turn a task's end
    /// opened, not the one before it — and `followup` stays, empty.
    #[test]
    fn finished_frame_carries_the_last_turns_reply() {
        let reply = run_reply(
            vec![
                row("user", "fix it", false),
                row("ling", "Fixed.", false),
                row("system", "Background task ended", false),
                row("ling", "The watcher ended.", false),
            ],
            DEFAULT_HOST,
        );
        let frame = finished_frame(
            "s1",
            LastRun {
                status: "completed",
                error: None,
                model: None,
                cannot_run: None,
                work_kept: false,
            },
            reply,
            vec![],
        );
        assert_eq!(frame["reply"], "The watcher ended.");
        assert_eq!(frame["followup"], serde_json::Value::Null);
    }

    /// A run's reply is its last turn's: the caller's prompt opens it, a
    /// background task's end is told in a turn of it, and a new prompt
    /// starts over.
    #[test]
    fn the_reply_is_the_last_turns_of_the_run() {
        let messages = vec![
            row("user", "first task", false),
            row("ling", "old answer", false),
            row("claude-code", "fix the bug", false),
            row("ling", "looking", false),
            row("system", "Tool Bash: ok", true),
            row("ling", "Fixed in abc123; tests pass.", false),
            row("system", "Background task sh-1 ended: completed", false),
            row("ling", "The watcher ended.", false),
            row("system", "Background task sh-2 ended: completed", false),
            row("ling", "", false),
        ];
        assert_eq!(
            run_reply(messages, DEFAULT_HOST).as_deref(),
            Some("The watcher ended.")
        );
        // A restart's continue turn, recall and compaction rows are no reply
        // of their own; the restart's turn goes on with the run.
        let mut restart = row("system", "The engine restarted (from 2.1.0 …", false);
        restart.client_id = Some("restart-1794602103-ling".into());
        let messages = vec![
            row("claude-code", "fix it", false),
            row("ling", "building", false),
            restart,
            row("memory-recall", "From memory: …", false),
            row("ling", "Done after the restart.", false),
            row("compaction", "Summary …", false),
        ];
        assert_eq!(
            run_reply(messages, DEFAULT_HOST).as_deref(),
            Some("Done after the restart.")
        );
        // A new prompt starts over: nothing from before answers it.
        let messages = vec![
            row("ling", "old answer", false),
            row("system", "notice", false),
            row("ling", "notice answer", false),
            row("claude-code", "next", false),
        ];
        assert_eq!(run_reply(messages, DEFAULT_HOST), None);
    }

    /// Whether a run is finished for its caller is decided by `wait_ready`
    /// alone: the running turn is read from `RunningWork` in that one
    /// function, so `await_run`, the wait stream, `agent_status` and `close`
    /// cannot each have their own rule again.
    #[test]
    fn a_runs_end_is_decided_in_wait_ready_alone() {
        let reads = include_str!("mcp_agent.rs")
            .matches(concat!("work", ".turn"))
            .count();
        assert_eq!(
            reads, 1,
            "a second reading of the running turn: ask wait_ready"
        );
    }
}

pub async fn stop(state: &Arc<ServerState>, session: &str) -> Result<String, String> {
    session_meta(state, session)?;
    let runs = state
        .manager
        .list_agent_runs(&PathBuf::new(), Some(session))
        .await
        .map_err(|e| e.to_string())?;
    let mut stopped = Vec::new();
    for run in runs.iter().filter(|r| {
        r.status == crate::engine::agent::AgentRunStatus::Running && r.parent_run_id.is_none()
    }) {
        let cancelled = state
            .manager
            .cancel_run_tree(&run.run_id)
            .await
            .map_err(|e| e.to_string())?;
        // A run waiting on a permission request stops now, not when it expires.
        super::api::agents::drop_pending_asks(state, &cancelled).await;
        stopped.extend(cancelled.into_iter().map(|r| r.run_id));
    }
    // A caller's Stop means the work stops: the shells this session still
    // runs in the background (a command past its foreground limit is moved
    // there) end too, and their ends wake no turn. Only this door stops a
    // delegated session; a person's own Stop in a chat keeps them (Hanli
    // 2026-12-17 「按你建议来」).
    crate::engine::background::end_session(&state.manager, session).await;
    Ok(serde_json::json!({"stopped": stopped}).to_string())
}

/// A calling host's permission mode, as `agent_run`'s `permission_mode`
/// names it — the one list of its words. The schema's enum, both
/// descriptions (`mcp::catalog`) and the grant are made from it
/// (lock: `structure_lock_tests::a_hosts_permission_words_are_written_once`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HostMode {
    Plan,
    Default,
    AcceptEdits,
    Auto,
    BypassPermissions,
}

impl HostMode {
    pub(crate) const ALL: [Self; 5] = [
        Self::Plan,
        Self::Default,
        Self::AcceptEdits,
        Self::Auto,
        Self::BypassPermissions,
    ];

    /// The word the host sends.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Default => "default",
            Self::AcceptEdits => "acceptEdits",
            Self::Auto => "auto",
            Self::BypassPermissions => "bypassPermissions",
        }
    }

    pub(crate) fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.word() == word)
    }

    /// What it grants in `write_dir`: `None` is read-only.
    pub(crate) fn grant(self) -> Option<PermissionMode> {
        match self {
            Self::Plan => None,
            Self::Default | Self::AcceptEdits => Some(PermissionMode::Edit),
            Self::Auto | Self::BypassPermissions => Some(PermissionMode::Admin),
        }
    }

    /// The words, grouped by what they grant, in [`Self::ALL`]'s order:
    /// `("plan", None)`, `("default/acceptEdits", Some(Edit))`, …
    pub(crate) fn by_grant() -> Vec<(String, Option<PermissionMode>)> {
        let mut groups: Vec<(String, Option<PermissionMode>)> = Vec::new();
        for mode in Self::ALL {
            match groups.iter_mut().find(|(_, g)| *g == mode.grant()) {
                Some((words, _)) => {
                    words.push('/');
                    words.push_str(mode.word());
                }
                None => groups.push((mode.word().to_string(), mode.grant())),
            }
        }
        groups
    }
}

/// The grant a new run's `permission_mode` gives in `write_dir`, if it has
/// one. No mode is admin there, as before `HostMode`.
fn permission_mapping(mode: Option<&str>, has_dir: bool) -> Result<Option<PermissionMode>, String> {
    let grant = match mode {
        None => Some(PermissionMode::Admin),
        Some(word) => HostMode::parse(word)
            .ok_or_else(|| format!("unknown permission_mode: {word}"))?
            .grant(),
    };
    Ok(grant.filter(|_| has_dir))
}

/// The configured default as the model it resolves to now, if it does.
fn live_default(
    models: &crate::provider::models::ModelManager,
    default: Option<&str>,
) -> Option<String> {
    default.and_then(|id| {
        crate::engine::model_choice::live(models, crate::engine::model_choice::Asker::Owner, id)
            .ok()
    })
}

/// Every model with whether it can be used now — `ready`, or the reason,
/// its reset time and what to do (`ModelManager::readiness_list`) — the
/// live default marked.
pub async fn readiness(state: &Arc<ServerState>) -> String {
    let config = state.manager.get_config_snapshot().await;
    let models = state.manager.models.read().await;
    let default = live_default(
        &models,
        config.routing.default_models.first().map(String::as_str),
    );
    models.readiness_list(default.as_deref()).to_string()
}

/// The session param holding the folder a write run was given at its start.
const WRITE_DIR_PARAM: &str = "write_dir";

/// Keep the folder `meta`'s run was given to write, at its start.
fn record_write_dir(meta: &mut crate::state_fs::sessions::SessionMeta, dir: &str) {
    meta.params.insert(WRITE_DIR_PARAM.into(), dir.into());
}

/// The worktree a close may remove: the one the session was given at its
/// start, wherever its folder has moved since.
fn given_worktree(meta: &crate::state_fs::sessions::SessionMeta) -> Result<String, String> {
    meta.params
        .get(WRITE_DIR_PARAM)
        .cloned()
        .ok_or_else(|| "worktree check failed: this session was given no folder to write".into())
}

fn worktree_decision(linked: bool, clean: bool, merged: bool) -> Result<(), String> {
    if !linked {
        return Err("worktree check failed: not a linked worktree root".into());
    }
    if !clean {
        return Err("clean check failed: worktree has changes".into());
    }
    if !merged {
        return Err("merged check failed: HEAD is not contained in a remote branch".into());
    }
    Ok(())
}

fn git(cwd: &std::path::Path, args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .map_err(|e| format!("git failed: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub async fn close(
    state: &Arc<ServerState>,
    session: &str,
    remove: bool,
) -> Result<String, String> {
    let meta = session_meta(state, session)?;
    let stopped = stop(state, session).await?;
    if !remove {
        return Ok(stopped);
    }
    let work = super::api::sessions::session_running_work(state, session).await;
    if !wait_ready(&work, state.manager.has_pending_turn(session)) {
        return Err("running check failed: work is still stopping; retry".into());
    }
    let given = given_worktree(&meta)?;
    let cwd = std::path::Path::new(&given);
    let root = git(cwd, &["rev-parse", "--show-toplevel"])?;
    let root_path = std::fs::canonicalize(&root).map_err(|e| e.to_string())?;
    let cwd_path = std::fs::canonicalize(cwd).map_err(|e| e.to_string())?;
    let dotgit = root_path.join(".git");
    let linked = root_path == cwd_path && dotgit.is_file();
    let clean = git(cwd, &["status", "--porcelain", "--untracked-files=all"])?.is_empty();
    let merged = !git(cwd, &["branch", "-r", "--contains", "HEAD"])?.is_empty();
    worktree_decision(linked, clean, merged)?;
    // git refuses to remove the worktree it runs in: run from the main checkout.
    let common = git(
        cwd,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let main = std::path::Path::new(&common)
        .parent()
        .ok_or("no main checkout")?;
    git(main, &["worktree", "remove", "--", &root])?;
    Ok(serde_json::json!({"stopped": stopped, "removed_worktree": root}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn mcp_driven_turn_status_clears_on_success_and_failure() {
        use std::cell::Cell;
        for fail in [false, true] {
            let busy = Cell::new(false);
            let result: Result<(), &str> = with_turn_status(
                async { busy.set(true) },
                async {
                    assert!(busy.get());
                    if fail {
                        Err("failed")
                    } else {
                        Ok(())
                    }
                },
                || async { busy.set(false) },
            )
            .await;
            assert_eq!(result.is_err(), fail);
            assert!(!busy.get());
        }
    }
    /// A delegate that `cd`s elsewhere moves its session's folder; a close
    /// with remove still names only the worktree it was given, and a session
    /// given none has none to remove.
    #[test]
    fn only_the_worktree_given_at_the_start_is_removed() {
        let mut meta = delegate_meta("s", "t", "ling", None, "claude-code", true, None);
        meta.set_cwd("/work/given");
        record_write_dir(&mut meta, "/work/given");
        meta.set_cwd("/work/sibling");
        assert_eq!(given_worktree(&meta).unwrap(), "/work/given");

        let mut read_run = delegate_meta("r", "t", "ling", None, "claude-code", false, None);
        read_run.set_cwd("/work/somewhere");
        assert!(given_worktree(&read_run).is_err());
    }

    #[test]
    fn mcp_agent_permission_mapping() {
        for (mode, expected) in [
            ("plan", None),
            ("default", Some(PermissionMode::Edit)),
            ("acceptEdits", Some(PermissionMode::Edit)),
            ("auto", Some(PermissionMode::Admin)),
            ("bypassPermissions", Some(PermissionMode::Admin)),
        ] {
            assert_eq!(permission_mapping(Some(mode), true).unwrap(), expected);
            assert_eq!(permission_mapping(Some(mode), false).unwrap(), None);
        }
        assert!(permission_mapping(Some("bad"), true).is_err());
        for mode in HostMode::ALL {
            assert_eq!(
                permission_mapping(Some(mode.word()), true).unwrap(),
                mode.grant()
            );
        }
        assert_eq!(
            permission_mapping(None, true).unwrap(),
            Some(PermissionMode::Admin)
        );
    }

    /// A delegate never holds Whole computer above read, whatever its mode
    /// and its caller's folders: its admin is in `write_dir` alone.
    #[test]
    fn a_delegate_holds_every_folder_at_read_at_most_permission() {
        let reads = || vec![("/r".to_string(), PermissionMode::Read)];
        let writes = || vec![("/w".to_string(), PermissionMode::Admin)];
        for mode in [None].into_iter().chain(HostMode::ALL.map(|m| Some(m.word()))) {
            let grant = permission_mapping(mode, true).unwrap();
            for workspace_only in [false, true] {
                let paths = delegate_paths("/repo", workspace_only, grant, reads(), writes());
                let every: Vec<_> = paths.iter().filter(|(path, _)| path == "*").collect();
                assert!(every.iter().all(|(_, m)| *m == PermissionMode::Read), "{mode:?}: {paths:?}");
            }
        }
    }

    #[test]
    fn mcp_agent_worktree_safety() {
        assert!(worktree_decision(true, true, true).is_ok());
        assert!(worktree_decision(false, true, true)
            .unwrap_err()
            .contains("worktree"));
        assert!(worktree_decision(true, false, true)
            .unwrap_err()
            .contains("clean"));
        assert!(worktree_decision(true, true, false)
            .unwrap_err()
            .contains("merged"));
    }
    #[test]
    fn mcp_agent_models_format() {
        // agent_status op=models: every model, its provider, the live
        // default marked once, and whether it can be used now.
        let manager = crate::provider::models::ModelManager::new_with_credentials(
            vec![],
            &crate::credentials::Credentials::default(),
        );
        let builtin = manager.list_models().first().unwrap().id.clone();
        let default = live_default(&manager, Some(&builtin));
        let result = manager.readiness_list(default.as_deref());
        let rows = result["models"].as_array().unwrap();
        assert_eq!(rows.len(), manager.list_models().len());
        let selected = rows.iter().find(|m| m["id"] == builtin).unwrap();
        assert_eq!(selected["default"], true);
        assert_eq!(
            selected["provider"],
            manager.provider_name(&builtin).unwrap()
        );
        assert_eq!(rows.iter().filter(|m| m["default"] == true).count(), 1);
        // Linggen Cloud's models are ticked rows: none is offered until ticked.
        assert!(!rows.iter().any(|m| m["id"] == "qwen3.8-flash"));
        assert!(rows.iter().all(|m| m["ready"].is_boolean()), "{result}");
    }
    #[test]
    fn mcp_agent_first_prompt_enters_cached_thread() {
        let mut history = vec![crate::message::ChatMessage::new("assistant", "first reply")];
        crate::server::chat::thread::seed_first_prompt(&mut history, "first prompt");
        assert_eq!(
            (history[0].role.as_str(), history[0].content.as_str()),
            ("user", "first prompt")
        );
        assert_eq!(history[1].content, "first reply");
    }
    #[test]
    fn mcp_agent_rejects_incompatible_options() {
        assert!(validate_options(Some("s"), Some("/tmp"), None).is_err());
        assert!(validate_options(Some("s"), None, Some("m")).is_err());
    }
    #[test]
    fn mcp_agent_rejects_unknown_session() {
        assert!(require_session::<()>("missing", None)
            .unwrap_err()
            .contains("unknown session"));
    }
    #[test]
    fn mcp_agent_rejects_unknown_model() {
        assert!(validate_model("bad", None, &["good".into()])
            .unwrap_err()
            .contains("good"));
    }
}

#[cfg(test)]
mod permit_tests {
    use super::*;
    use crate::engine::permission::{
        build_caller_question, build_exceeds_ceiling_question, check_permission,
        parse_exceeds_ceiling_answer, PermissionAction, PermissionCheckResult, SessionPermissions,
    };
    use crate::engine::tools::{AskUserBridge, CallerPermissionRequest, PendingAskUser};
    use std::collections::HashMap;
    use std::time::Duration;
    use tokio::sync::Mutex;

    type Pending = Arc<Mutex<HashMap<String, PendingAskUser>>>;

    fn request(dir: Option<&str>) -> CallerPermissionRequest {
        CallerPermissionRequest {
            tool: "Bash".into(),
            summary: "touch ~/out/file".into(),
            command: None,
            level: PermissionMode::Edit,
            path: "~/out/file".into(),
            dir: dir.map(str::to_string),
            reason: Some("make the marker".into()),
            outward: false,
        }
    }

    fn question(dir: Option<&str>) -> crate::engine::tools::AskUserQuestion {
        let dirs: Vec<String> = dir.into_iter().map(str::to_string).collect();
        build_caller_question(
            "touch ~/out/file",
            &PermissionMode::Edit,
            "~/out/file",
            &dirs,
        )
    }

    fn bridge(pending: &Pending, session: &str) -> AskUserBridge {
        AskUserBridge {
            events_tx: crate::engine::event_bus::EventBus::new(16),
            pending: pending.clone(),
            session_id: Some(session.into()),
        }
    }

    /// Raise a caller request in `session`, answer it with `decision`, and
    /// return what the waiting gate would act on.
    async fn ask_and_answer(
        decision: &str,
        scope: Option<&str>,
        dir: Option<&str>,
    ) -> (Result<String, String>, Option<PermissionAction>) {
        let pending: Pending = Default::default();
        let question = question(dir);
        let offered: Vec<String> = question.options.iter().map(|o| o.label.clone()).collect();
        let b = bridge(&pending, "s1");
        let req = request(dir);
        let ask = tokio::spawn(async move {
            crate::engine::tool_exec::ask_on_bridge(
                &b,
                ("ling".into(), None, None),
                question,
                Some(req),
                Duration::from_secs(5),
            )
            .await
        });
        let id = loop {
            if let Some(id) = pending.lock().await.keys().next().cloned() {
                break id;
            }
            tokio::task::yield_now().await;
        };
        let answered = answer_request(
            (&pending, &crate::engine::event_bus::EventBus::new(4)),
            "s1",
            &id,
            decision,
            scope,
        )
        .await;
        if answered.is_err() {
            ask.abort();
            return (answered, None);
        }
        let answers = ask.await.unwrap().flatten().expect("answered");
        let action = parse_exceeds_ceiling_answer(&answers, &PermissionMode::Edit, &offered);
        (answered, Some(action))
    }

    #[tokio::test]
    async fn permit_allow_once_runs_that_action() {
        let (_, action) = ask_and_answer("allow_once", None, Some("~/out")).await;
        assert_eq!(action, Some(PermissionAction::AllowOnce));
    }

    #[tokio::test]
    async fn permit_allow_session_grants_folder_or_path_only() {
        let (_, dir) = ask_and_answer("allow_session", Some("dir"), Some("~/out")).await;
        assert_eq!(
            dir,
            Some(PermissionAction::AllowDirectory {
                all: false,
                mode: PermissionMode::Edit,
                path: "~/out".into()
            })
        );
        let (_, default) = ask_and_answer("allow_session", None, Some("~/out")).await;
        assert_eq!(default, dir);
        let (_, path) = ask_and_answer("allow_session", Some("path"), Some("~/out")).await;
        assert_eq!(
            path,
            Some(PermissionAction::AllowDirectory {
                all: false,
                mode: PermissionMode::Edit,
                path: "~/out/file".into()
            })
        );
        // An ungrantable folder (home itself) offers the path, not the folder.
        let (err, _) = ask_and_answer("allow_session", Some("dir"), None).await;
        assert!(err.unwrap_err().contains("scope"));
        let (_, fallback) = ask_and_answer("allow_session", None, None).await;
        assert_eq!(fallback, path);
    }

    #[tokio::test]
    async fn an_outward_request_is_answered_once_or_denied_never_for_the_session() {
        use crate::engine::permission::build_outward_question;
        for (decision, scope) in [("allow_session", None), ("allow_session", Some("path"))] {
            let pending: Pending = Default::default();
            let question =
                build_outward_question("Bash cargo publish", &PermissionMode::Admin, "~/w");
            let req = CallerPermissionRequest {
                tool: "Bash".into(),
                summary: "cargo publish".into(),
                command: None,
                level: PermissionMode::Admin,
                path: "~/w".into(),
                dir: None,
                reason: None,
                outward: true,
            };
            assert_eq!(serde_json::to_value(&req).unwrap()["outward"], true);
            let b = bridge(&pending, "s1");
            let ask = tokio::spawn(async move {
                crate::engine::tool_exec::ask_on_bridge(
                    &b,
                    ("ling".into(), None, None),
                    question,
                    Some(req),
                    Duration::from_secs(5),
                )
                .await
            });
            let id = loop {
                if let Some(id) = pending.lock().await.keys().next().cloned() {
                    break id;
                }
                tokio::task::yield_now().await;
            };
            let refused = answer_request(
                (&pending, &crate::engine::event_bus::EventBus::new(4)),
                "s1",
                &id,
                decision,
                scope,
            )
            .await;
            assert!(
                refused.as_ref().unwrap_err().contains("allow_once or deny"),
                "{refused:?}"
            );
            // Still pending: the caller can answer it once.
            let label = answer_request(
                (&pending, &crate::engine::event_bus::EventBus::new(4)),
                "s1",
                &id,
                "allow_once",
                None,
            )
            .await
            .unwrap();
            assert_eq!(label, crate::engine::permission::ALLOW);
            assert!(ask.await.unwrap().flatten().is_some());
        }
    }

    #[tokio::test]
    async fn permit_deny_refuses() {
        let (_, action) = ask_and_answer("deny", None, Some("~/out")).await;
        assert_eq!(action, Some(PermissionAction::Deny));
        let (err, _) = ask_and_answer("maybe", None, Some("~/out")).await;
        assert!(err.unwrap_err().contains("unknown decision"));
    }

    #[tokio::test]
    async fn unanswered_request_times_out_and_is_gone() {
        let pending: Pending = Default::default();
        let b = bridge(&pending, "s1");
        let answer = crate::engine::tool_exec::ask_on_bridge(
            &b,
            ("ling".into(), None, None),
            question(None),
            Some(request(None)),
            Duration::from_millis(30),
        )
        .await;
        assert!(answer.is_none(), "a timeout is no answer");
        assert!(pending.lock().await.is_empty());
    }

    #[tokio::test]
    async fn permit_answers_only_its_own_sessions_caller_requests() {
        let pending: Pending = Default::default();
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let (tx2, _rx2) = tokio::sync::oneshot::channel();
        {
            let mut map = pending.lock().await;
            map.insert(
                "other".into(),
                PendingAskUser {
                    agent_id: "ling".into(),
                    questions: vec![question(None)],
                    sender: tx,
                    session_id: Some("s2".into()),
                    run_id: None,
                    call: None,
                    caller_request: Some(request(None)),
                },
            );
            // A person's prompt in the same session: not the caller's to answer.
            let card =
                build_exceeds_ceiling_question("x", &PermissionMode::Edit, "~/out/file", &[]);
            map.insert(
                "person".into(),
                PendingAskUser {
                    agent_id: "ling".into(),
                    questions: vec![card],
                    sender: tx2,
                    session_id: Some("s1".into()),
                    run_id: None,
                    call: None,
                    caller_request: None,
                },
            );
        }
        assert!(answer_request(
            (&pending, &crate::engine::event_bus::EventBus::new(4)),
            "s1",
            "other",
            "allow_once",
            None
        )
        .await
        .is_err());
        assert!(answer_request(
            (&pending, &crate::engine::event_bus::EventBus::new(4)),
            "s1",
            "person",
            "allow_once",
            None
        )
        .await
        .is_err());
        assert!(answer_request(
            (&pending, &crate::engine::event_bus::EventBus::new(4)),
            "s1",
            "missing",
            "deny",
            None
        )
        .await
        .is_err());
        assert_eq!(
            pending.lock().await.len(),
            2,
            "refusals leave requests pending"
        );
        assert!(caller_requests(&*pending.lock().await, "s1").is_empty());
        let rows = caller_requests(&*pending.lock().await, "s2");
        assert_eq!(
            (rows[0]["id"].as_str(), rows[0]["level"].as_str()),
            (Some("other"), Some("edit"))
        );
    }

    #[test]
    fn deny_floor_is_never_a_request() {
        let mut perms = SessionPermissions {
            interactive: false,
            ask_caller: true,
            ..Default::default()
        };
        perms.set_path_mode("/tmp/wd", PermissionMode::Admin);
        for cmd in ["sudo -n true", "rm -rf /", "ls && sudo rm /etc/foo"] {
            let result = check_permission(
                "Bash",
                Some(cmd),
                None,
                std::path::Path::new("/tmp/wd"),
                &perms,
                None,
            );
            assert!(
                matches!(result, PermissionCheckResult::Blocked(_)),
                "{cmd}: {result:?}"
            );
        }
    }

    #[test]
    fn caller_question_offers_no_session_wide_grant() {
        let q = build_caller_question("touch", &PermissionMode::Edit, "~/a/f", &["~/a".into()]);
        let labels: Vec<&str> = q.options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "grant:at:edit:~/a",
                "grant:at:edit:~/a/f",
                "Allow",
                "Deny"
            ]
        );
        // The person's card offers no "Allow": that label denies there.
        let card = build_exceeds_ceiling_question(
            "touch",
            &PermissionMode::Edit,
            "~/a/f",
            &["~/a".into()],
        );
        let offered: Vec<String> = card.options.iter().map(|o| o.label.clone()).collect();
        let once = crate::engine::tools::AskUserAnswer {
            question_index: 0,
            selected: vec!["Allow".into()],
            custom_text: None,
        };
        assert_eq!(
            parse_exceeds_ceiling_answer(&[once], &PermissionMode::Edit, &offered),
            PermissionAction::Deny
        );
    }

    #[test]
    fn ask_caller_persists_only_when_set() {
        let dir = tempfile::tempdir().unwrap();
        SessionPermissions::default().save(dir.path());
        assert!(!std::fs::read_to_string(dir.path().join("permission.json"))
            .unwrap()
            .contains("ask_caller"));
        SessionPermissions {
            interactive: false,
            ask_caller: true,
            ..Default::default()
        }
        .save(dir.path());
        assert!(SessionPermissions::load(dir.path()).ask_caller);
    }

    #[test]
    fn stream_tells_each_request_once_then_finished() {
        let mut told = std::collections::HashMap::new();
        let now = tokio::time::Instant::now();
        let interval = Duration::from_millis(20);
        let rows = vec![serde_json::json!({"id": "r1", "tool": "Bash"})];
        let first = new_requests(&rows, &mut told, "s1", now, interval);
        assert_eq!(first[0]["type"], "permission_request");
        assert_eq!(first[0]["request"]["id"], "r1");
        assert!(new_requests(&rows, &mut told, "s1", now, interval).is_empty());
        assert_eq!(
            new_requests(&rows, &mut told, "s1", now + interval, interval)[0]["request"]["id"],
            "r1"
        );
        let done = finished_frame(
            "s1",
            LastRun {
                status: "completed",
                error: None,
                model: None,
                cannot_run: None,
                work_kept: false,
            },
            Some("ok".into()),
            vec![],
        );
        assert_eq!(
            (
                done["type"].as_str(),
                done["status"].as_str(),
                done["reply"].as_str()
            ),
            (Some("finished"), Some("completed"), Some("ok"))
        );
        assert!(done["denied"].is_array() && done["session_id"] == "s1");
    }

    #[test]
    fn still_running_names_the_stream_events() {
        let text = still_running_text(9527, "s1");
        assert!(text.contains("ws://127.0.0.1:9527/api/agent/wait?session_id=s1"));
        assert!(
            text.contains("permission_request")
                && text.contains("finished")
                && text.contains("agent_permit")
        );
        // A watch can expire (Claude Code's Monitor caps at 30 min) while the
        // run goes on: the caller re-arms instead of giving up or polling.
        assert!(text.contains("still says running, start a new watch"));
    }

    pub(super) fn manager() -> Arc<crate::engine::agent::AgentManager> {
        crate::engine::agent::AgentManager::new(
            crate::config::Config::default(),
            None,
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            crate::engine::InterfaceMode::Web,
        )
        .0
    }

    fn record(
        id: &str,
        status: crate::engine::agent::AgentRunStatus,
    ) -> crate::engine::agent::AgentRunRecord {
        crate::engine::agent::AgentRunRecord {
            run_id: id.into(),
            repo_path: String::new(),
            session_id: "s1".into(),
            agent_id: "ling".into(),
            agent_kind: None,
            parent_run_id: None,
            status,
            detail: None,
            started_at: 1,
            ended_at: None,
            model: None,
            aloud: false,
        }
    }

    #[test]
    fn a_delegated_session_does_not_switch_models_unless_asked() {
        assert!(!new_session_fallback(None));
        assert!(!new_session_fallback(Some(false)));
        assert!(new_session_fallback(Some(true)));
        // The meta `run` stores for the new session carries it.
        let meta = |asked| delegate_meta("s", "t", "ling", None, "claude-code", false, asked);
        assert_eq!(meta(None).model_fallback, Some(false));
        assert_eq!(meta(Some(true)).model_fallback, Some(true));
        assert!(!meta(None).allows_model_fallback());
        assert!(meta(Some(true)).allows_model_fallback());
    }

    /// The meta `run` keeps is a delegate's: its spec keeps its toolset and
    /// answers to its caller (`engine::session_spec`).
    #[test]
    fn a_delegated_session_is_the_delegate_preset() {
        use crate::engine::session_spec::{Permission, Preset, SessionSpec, Tools};
        for write in [false, true] {
            let meta = delegate_meta("s", "t", "ling", None, "claude-code", write, None);
            let spec = SessionSpec::of(&meta);
            assert_eq!(spec.preset, Preset::Delegate);
            assert_eq!(spec.tools, Tools::Delegate { write });
            assert_eq!(spec.permission, Permission::AskCaller);
            assert_eq!(spec.model_fallback, Some(false));
        }
    }

    /// The kept record of a caller's preset grants changes none of it.
    #[test]
    fn a_kept_preset_record_leaves_the_delegate_preset() {
        use crate::engine::session_spec::{Permission, Preset, SessionSpec, Tools};
        let mut meta = delegate_meta("s", "t", "ling", None, "claude-code", true, None);
        meta.params
            .insert(crate::server::mcp_grants::GRANTS_PARAM.into(), "{}".into());
        let spec = SessionSpec::of(&meta);
        assert_eq!(spec.preset, Preset::Delegate);
        assert_eq!(spec.tools, Tools::Delegate { write: true });
        assert_eq!(spec.permission, Permission::AskCaller);
    }

    #[test]
    fn the_tool_offers_an_optional_model_fallback() {
        let schema = crate::server::mcp::tool_schema("agent_run").unwrap();
        assert_eq!(schema["properties"]["model_fallback"]["type"], "boolean");
        assert!(schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .all(|k| k != "model_fallback"));
    }

    #[test]
    fn a_failure_names_the_model_when_the_provider_did_not() {
        let auth = "AUTH_REQUIRED: ChatGPT session expired. Sign in with ChatGPT to continue.";
        let said = naming_model(auth.into(), Some("gpt-6.1-sol"));
        assert!(
            said.starts_with("model 'gpt-6.1-sol' failed: AUTH_REQUIRED:"),
            "{said}"
        );
        // Already named (a switching-off failure): left as it is.
        let named = "MODEL_FAILED: model 'gpt-6.1-sol' failed (rate limit): x".to_string();
        assert_eq!(naming_model(named.clone(), Some("gpt-6.1-sol")), named);
        assert_eq!(naming_model(auth.into(), None), auth);
    }

    #[test]
    fn the_last_run_names_its_model_and_why_it_failed() {
        use crate::engine::agent::AgentRunStatus::{Completed, Failed, Running};
        let manager = manager();
        // Nothing on record: an idle session reads as completed.
        let idle = last_run(&manager, "s1");
        assert_eq!(
            (idle.status, idle.error, idle.model),
            ("completed", None, None)
        );
        // While it runs: running, and the model answering so far.
        manager.run_store.add_run(&record("r1", Running));
        manager.run_store.set_model("r1", "gpt-6.1-sol");
        let running = last_run(&manager, "s1");
        assert_eq!(
            (running.status, running.model.as_deref()),
            ("running", Some("gpt-6.1-sol"))
        );
        // Failed: the run leaves the store; the session keeps how it ended.
        let mut done = manager.run_store.get_run("r1").unwrap();
        done.status = Failed;
        done.detail = Some("MODEL_FAILED: model 'gpt-6.1-sol' failed (rate limit): 429".into());
        manager.run_store.record_outcome(&done);
        manager.run_store.remove_run("r1");
        let failed = last_run(&manager, "s1");
        assert_eq!(failed.status, "failed");
        assert!(failed.error.as_deref().unwrap().contains("gpt-6.1-sol"));
        assert_eq!(failed.model.as_deref(), Some("gpt-6.1-sol"));
        assert_eq!(failed_error(&manager, "s1"), failed.error);
        // A later completed run replaces it: no stale error.
        let mut ok = record("r2", Completed);
        ok.model = Some("deepseek-flash".into());
        manager.run_store.record_outcome(&ok);
        let after = last_run(&manager, "s1");
        assert_eq!(
            (after.status, after.error, after.model.as_deref()),
            ("completed", None, Some("deepseek-flash"))
        );
        assert_eq!(failed_error(&manager, "s1"), None);
    }

    #[test]
    fn the_finished_frame_carries_error_and_model() {
        let frame = finished_frame(
            "s1",
            LastRun {
                status: "failed",
                error: Some("MODEL_FAILED: model 'm' failed".into()),
                model: Some("m".into()),
                cannot_run: Some(crate::cannot_run::CannotRun::UsageLimit {
                    model: Some("m".into()),
                    resets_at: "2999-01-01T00:00:00Z".into(),
                    resets_in_secs: 0,
                }),
                work_kept: true,
            },
            None,
            vec![],
        );
        assert_eq!(frame.get("followup"), Some(&serde_json::Value::Null));
        assert_eq!(frame["status"], "failed");
        assert_eq!(frame["error"], "MODEL_FAILED: model 'm' failed");
        assert_eq!(frame["model"], "m");
        // Why it could not go on, a field of its own: the reason, its
        // reset, the model, and that the session's work is kept.
        let why = &frame["cannot_run"];
        assert_eq!(why["reason"], "usage_limit", "{frame}");
        assert_eq!(why["model"], "m");
        assert_eq!(why["resets_at"], "2999-01-01T00:00:00Z");
        assert!(
            why["resets_in_secs"].as_u64().unwrap() > 0,
            "counted when read"
        );
        assert_eq!(why["work_kept"], true);
        assert!(why["line"].as_str().unwrap().contains("never retry before"));
    }

    #[tokio::test]
    async fn a_new_run_forgets_how_the_last_one_ended() {
        use crate::engine::agent::AgentRunStatus::Failed;
        let manager = manager();
        let mut old = record("r0", Failed);
        old.detail = Some("the last turn's model failed".into());
        manager.run_store.record_outcome(&old);
        assert!(failed_error(&manager, "s1").is_some());
        let dir = tempfile::tempdir().unwrap();
        manager
            .begin_agent_run(dir.path(), Some("s1"), "ling", None, None)
            .await
            .unwrap();
        // Running now, and nothing of the turn before is read as its result.
        assert_eq!(failed_error(&manager, "s1"), None);
        assert_eq!(last_run(&manager, "s1").status, "running");
    }

    #[test]
    fn a_subagents_run_is_not_the_sessions_outcome() {
        let manager = manager();
        let mut child = record("c1", crate::engine::agent::AgentRunStatus::Failed);
        child.parent_run_id = Some("r1".into());
        manager.run_store.record_outcome(&child);
        assert!(manager.run_store.outcome("s1").is_none());
    }

    /// The `permission.json` a new delegated run starts with, byte for byte:
    /// a read run on its workspace, a plan run, and a write run.
    #[test]
    fn a_delegated_runs_permission_file_is_pinned() {
        let file = |workspace_only, grant| {
            let dir = tempfile::tempdir().unwrap();
            let meta = delegate_meta("s", "t", "ling", None, "claude-code", true, None);
            let mut spec = SessionSpec::of(&meta);
            seed_permissions(&mut spec, dir.path(), "/w/wt", workspace_only, grant);
            std::fs::read_to_string(dir.path().join("permission.json")).unwrap()
        };
        let row = |path: &str, mode: &str| {
            format!("    {{\n      \"path\": \"{path}\",\n      \"mode\": \"{mode}\"\n    }}")
        };
        let whole = |rows: &[String]| {
            format!(
                "{{\n  \"path_modes\": [\n{}\n  ],\n  \"interactive\": false,\n  \"ask_caller\": true\n}}",
                rows.join(",\n")
            )
        };
        assert_eq!(file(true, None), whole(&[row("/w/wt", "read")]));
        assert_eq!(file(false, None), whole(&[row("*", "read")]));
        assert_eq!(
            file(false, Some(PermissionMode::Edit)),
            whole(&[row("*", "read"), row("/w/wt", "edit")])
        );
        assert_eq!(
            file(false, Some(PermissionMode::Admin)),
            whole(&[row("*", "read"), row("/w/wt", "admin")])
        );
    }

    /// A caller's sifted preset lands in the file: reads before the run's
    /// folder, writes after it at its level; nothing else moves.
    #[test]
    fn a_callers_preset_is_seeded_in_order() {
        use crate::server::mcp_grants::{Granted, Sifted};
        let dir = tempfile::tempdir().unwrap();
        let meta = delegate_meta("s", "t", "ling", None, "claude-code", true, None);
        let preset = Sifted {
            granted: Granted {
                read: vec!["/w".into()],
                write: vec!["/out".into()],
            },
            refused: vec![],
        };
        seed_permissions_with(
            &mut SessionSpec::of(&meta),
            dir.path(),
            "/w/wt",
            false,
            Some(PermissionMode::Edit),
            Some(&preset),
        );
        let perms = SessionPermissions::load(dir.path());
        let table: Vec<(&str, PermissionMode)> = perms
            .path_modes
            .iter()
            .map(|pm| (pm.path.as_str(), pm.mode))
            .collect();
        assert_eq!(
            table,
            [
                ("*", PermissionMode::Read),
                ("/w", PermissionMode::Read),
                ("/w/wt", PermissionMode::Edit),
                ("/out", PermissionMode::Edit),
            ]
        );
        assert!(!perms.interactive && perms.ask_caller);
        // An empty preset writes the file a run without one gets.
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut spec = SessionSpec::of(&meta);
        seed_permissions(
            &mut spec,
            a.path(),
            "/w/wt",
            false,
            Some(PermissionMode::Edit),
        );
        let empty = Sifted::default();
        seed_permissions_with(
            &mut spec,
            b.path(),
            "/w/wt",
            false,
            Some(PermissionMode::Edit),
            Some(&empty),
        );
        let read = |d: &tempfile::TempDir| std::fs::read(d.path().join("permission.json")).unwrap();
        assert_eq!(read(&a), read(&b));
    }

    #[test]
    fn the_tool_offers_optional_grants() {
        let schema = crate::server::mcp::tool_schema("agent_run").unwrap();
        let grants = &schema["properties"]["grants"];
        assert_eq!(grants["type"], "object");
        for key in ["read", "write"] {
            assert_eq!(grants["properties"][key]["type"], "array", "{key}");
        }
        assert!(grants["properties"].get("tools").is_none());
        assert!(!grants["description"].as_str().unwrap().contains("tools"));
        assert!(schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .all(|k| k != "grants"));
    }

    #[test]
    fn delegate_toolset_widens_only_for_write() {
        let read = delegate_tool_scope(false).unwrap();
        let write = delegate_tool_scope(true).unwrap();
        assert!(!read.contains("Bash") && write.contains("Bash") && write.contains("Edit"));
        assert!(!write.contains("Task") && !write.contains("AskUser"));
        // A delegated run reaches no app but through its own tools: AppTool
        // is not on either list.
        assert!(!read.contains("AppTool") && !write.contains("AppTool"));
    }
}

#[cfg(test)]
mod write_root_tests {
    /// The folder a write run is handed is never Linggen's own folder, one
    /// inside it, or one holding it — the rule preset grants follow, because
    /// both ask `write_root`.
    #[test]
    fn a_write_run_is_never_handed_linggens_own_folder() {
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join(".linggen");
        std::fs::create_dir_all(own.join("config")).unwrap();
        let work = home.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        for inside in [own.clone(), own.join("config")] {
            assert!(
                super::write_root(&inside.to_string_lossy(), &own).is_err(),
                "handed out: {}",
                inside.display()
            );
        }
        // A folder holding Linggen's own is refused too.
        assert_eq!(
            super::write_root(&home.path().to_string_lossy(), &own).unwrap_err(),
            super::OWN_FOLDER_REFUSED
        );
        assert!(super::write_root(&work.to_string_lossy(), &own).is_ok());
    }
}
