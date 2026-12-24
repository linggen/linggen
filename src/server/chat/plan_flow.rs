use crate::engine::agent::AgentManager;
use crate::engine::turn_place::entrance::{
    LiveState, ModelStep, SessionOnTools, SessionTurn,
};
use crate::engine::{AgentEngine, Plan, PlanStatus};
use crate::server::chat::helpers::{
    emit_outcome_event, persist_message_only,
};
use crate::server::{ServerEvent, ServerState};
use axum::{extract::State, http::StatusCode, response::IntoResponse, Json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Mutex;

use super::handler::resolve_request_root;
use super::runtime::{
    push_user_turn_with_recall, run_loop_with_tracking, send_thinking_status,
    spawn_thinking_forwarder, unwire_inbox, wire_engine_bridges,
    wire_inbox,
};
use super::types::{EditPlanRequest, PlanActionRequest};
use super::ChatRunCtx;

/// Dispatch plan mode: agent researches codebase and produces a structured plan (read-only).
pub(super) async fn run_plan_dispatch(ctx: &ChatRunCtx, engine: &mut crate::engine::AgentEngine) {
    send_thinking_status(ctx, "Planning").await;

    // Extract task from "/plan <task>" prefix or use full message.
    let task_text = ctx
        .clean_msg
        .strip_prefix("/plan ")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| ctx.clean_msg.trim());

    engine.forget_plan();
    let (thinking_tx, thinking_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut run = crate::engine::turn_place::RunSetup::task(task_text)
        .planning()
        .thinking(Some(thinking_tx));
    // Forward images so the plan-mode sub-loop can see them (pending_images
    // was consumed by std::mem::take in the previous loop's prepare_loop_messages).
    if !engine.has_pending_images() && !ctx.images.is_empty() {
        run = run.images(ctx.images.clone());
    }
    engine.begin_run(run);
    push_user_turn_with_recall(ctx, engine).await;

    wire_inbox(ctx, engine);
    wire_engine_bridges(&ctx.state, engine, ctx.session_id.clone());

    spawn_thinking_forwarder(
        thinking_rx,
        ctx.events_tx.clone(),
        ctx.agent_id.clone(),
        ctx.session_id.clone(),
    );

    let outcome = run_loop_with_tracking(
        &ctx.manager,
        &ctx.root,
        engine,
        &ctx.agent_id,
        ctx.session_id.as_deref(),
        "chat:plan",
        &ctx.events_tx,
    )
    .await;

    unwire_inbox(ctx, engine);

    match outcome {
        Ok(ref out) => {
            // A plan reaches the UI via PlanUpdate; any other reply was
            // already shown and saved by the engine (as in `structured`).
            if let crate::engine::AgentOutcome::Plan(ref plan) = out {
                let plan_json = serde_json::json!({ "type": "plan", "plan": plan }).to_string();
                persist_message_only(
                    &ctx.manager,
                    &ctx.root,
                    &ctx.agent_id,
                    &ctx.agent_id,
                    "user",
                    &plan_json,
                    ctx.session_id.as_deref(),
                    false,
                    engine.last_run_id.as_deref(),
                )
                .await;
            }
            emit_outcome_event(ctx, out, engine.last_run_id.as_deref()).await;
            if let crate::engine::AgentOutcome::Plan(ref plan) = out {
                ctx.manager
                    .set_pending_plan(
                        &ctx.root.to_string_lossy(),
                        &ctx.agent_id,
                        ctx.session_id.as_deref(),
                        plan.clone(),
                    )
                    .await;
            }
        }
        Err(err) => {
            super::helpers::end_failed_turn(ctx, engine.last_run_id.as_deref(), &err).await;
        }
    }
    let _ = ctx.events_tx.send(ServerEvent::StateUpdated);
}

/// Run the execution loop for an approved plan on `task`. Wires
/// thinking/interrupt channels, runs the loop, and emits outcome events.
/// Engine must already have the plan set.
/// How the run ended.
pub(super) async fn run_plan_execution(
    ctx: &ChatRunCtx,
    engine: &mut crate::engine::AgentEngine,
    task: String,
) -> RunEnd {
    let (thinking_tx, thinking_rx) = tokio::sync::mpsc::unbounded_channel();
    engine.begin_run(crate::engine::turn_place::RunSetup::task(task).thinking(Some(thinking_tx)));
    wire_inbox(ctx, engine);
    wire_engine_bridges(&ctx.state, engine, ctx.session_id.clone());

    spawn_thinking_forwarder(
        thinking_rx,
        ctx.events_tx.clone(),
        ctx.agent_id.clone(),
        ctx.session_id.clone(),
    );

    send_thinking_status(ctx, "Executing plan").await;

    let exec_outcome = run_loop_with_tracking(
        &ctx.manager,
        &ctx.root,
        engine,
        &ctx.agent_id,
        ctx.session_id.as_deref(),
        "chat:plan-execution",
        &ctx.events_tx,
    )
    .await;

    unwire_inbox(ctx, engine);

    let ended = run_end(&exec_outcome);
    match exec_outcome {
        Ok(ref out) => {
            emit_outcome_event(ctx, out, engine.last_run_id.as_deref()).await;
            // Done (AgentOutcome::None): emit last_assistant_text so the UI
            // shows the completion summary.
            if matches!(out, crate::engine::AgentOutcome::None) {
                if let Some(text) = &engine.last_assistant_text {
                    if !text.is_empty() {
                        let _ = ctx.events_tx.send(ServerEvent::Message {
                            from: ctx.agent_id.clone(),
                            to: "user".to_string(),
                            content: text.clone(),
                            session_id: ctx.session_id.clone(),
                            run_id: None,
                            parent_agent_id: None,
                            client_id: None,
                            via: None,
                            via_note: None,
                            images: Vec::new(),
                            offers: Vec::new(),
                        });
                    }
                }
            }
        }
        Err(err) => {
            super::helpers::end_failed_turn(ctx, engine.last_run_id.as_deref(), &err).await;
        }
    }
    let _ = ctx.events_tx.send(ServerEvent::StateUpdated);
    ended
}

/// How a plan's run ended: it ran, the person stopped it, or it failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RunEnd {
    Ran,
    Stopped,
    Failed,
}

/// How the run that came back as `outcome` ended (`engine::is_stopped` is
/// the one check for a stop).
fn run_end<T>(outcome: &anyhow::Result<T>) -> RunEnd {
    match outcome {
        Ok(_) => RunEnd::Ran,
        Err(err) if crate::engine::is_stopped(err) => RunEnd::Stopped,
        Err(_) => RunEnd::Failed,
    }
}

/// The place a plan was made in (`TurnPlace::key`), as its row names it.
type Stamp = Option<String>;

/// Where an approved plan runs: the place of the turn that made it, in a
/// day's session; anywhere else the session's own (`turn_place::told_in`).
fn plan_place(
    manager: &crate::engine::agent::AgentManager,
    session_id: &str,
    stamp: &Stamp,
) -> crate::engine::turn_place::TurnPlace {
    super::turn_place::told_in(manager, session_id, stamp.as_deref())
}

/// The place of the plan `agent_id` waits on in `session_id`: that of its
/// newest plan row still waiting for the person — the plan being decided,
/// whichever place made it. What is written of the plan afterwards — an
/// edit, an approval, its run, a rejection — names it. Only a day's session
/// names a plan's place; anywhere else its rows are as before.
fn plan_stamp(manager: &crate::engine::agent::AgentManager, session_id: &str, agent_id: &str) -> Stamp {
    if !crate::state_fs::day_session::is_day_session(session_id) {
        return None;
    }
    let rows = manager.global_sessions.get_chat_history(session_id).unwrap_or_default();
    rows.iter()
        .rev()
        .filter(|r| r.from_id == agent_id)
        .find(|r| waiting_plan(&r.content))
        .and_then(|r| r.place.clone())
}

/// Whether `content` is a plan row still waiting for the person.
fn waiting_plan(content: &str) -> bool {
    let Ok(row) = serde_json::from_str::<serde_json::Value>(content) else {
        return false;
    };
    row["type"] == "plan" && row["plan"]["status"] == "planned"
}

/// Keep `line` in the session, in the plan's place, and send it.
async fn say_of_plan(
    state: &Arc<ServerState>,
    (agent_id, from, to): (&str, &str, &str),
    line: &str,
    (session_id, stamp): (Option<&str>, &Stamp),
) {
    let sid = session_id.unwrap_or("default");
    let place = stamp.clone();
    let row = crate::state_fs::sessions::ChatMsg {
        run_id: None,
        via: None,
        via_note: None,
        agent_id: agent_id.to_string(),
        from_id: from.to_string(),
        to_id: to.to_string(),
        content: line.to_string(),
        timestamp: crate::util::now_ts_secs(),
        is_observation: false,
        client_id: None,
        failed: false,
        images: Vec::new(),
        place,
        heard: false,
        side: None,
        offers: Vec::new(),
        card: None,
    };
    let event = ServerEvent::Message {
        from: from.to_string(),
        to: to.to_string(),
        content: line.to_string(),
        session_id: session_id.map(str::to_string),
        run_id: None,
        parent_agent_id: None,
        client_id: None,
        via: None,
        via_note: None,
        images: Vec::new(),
        offers: Vec::new(),
    };
    let _ = state.events_tx.send(event);
    if let Err(e) = state.manager.global_sessions.add_chat_message(sid, &row) {
        tracing::warn!("[plan] could not keep a line of {sid}: {e}");
    }
}

/// Send the plan's new state.
fn send_plan_update(state: &Arc<ServerState>, agent_id: String, plan: Plan, session_id: Option<String>) {
    let event = ServerEvent::PlanUpdate {
        agent_id,
        plan,
        session_id,
    };
    let _ = state.events_tx.send(event);
}

/// Recover a pending plan from persisted session messages after server restart.
/// Scans the session history backwards for the last plan message `agent_id`
/// issued — the most recent of its plans decides whether it has one pending;
/// another member's plans in a shared session are not its.
async fn recover_plan_from_session(
    manager: &AgentManager,
    agent_id: &str,
    session_id: Option<&str>,
) -> Option<crate::engine::Plan> {
    let sid = session_id.unwrap_or("default");
    let messages = manager.global_sessions.get_chat_history(sid).ok()?;
    for msg in messages.iter().rev().filter(|m| m.from_id == agent_id) {
        // Plain-text messages sit between the plan and the tail of the
        // history — skip them. Bailing out here (`.ok()?`) made recovery dead
        // for every plan that wasn't the very last message in the session.
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&msg.content) else {
            continue;
        };
        if parsed.get("type").and_then(|v| v.as_str()) != Some("plan") {
            continue;
        }
        let Some(plan_val) = parsed.get("plan") else {
            continue;
        };
        let Ok(plan) = serde_json::from_value::<crate::engine::Plan>(plan_val.clone()) else {
            continue;
        };
        if plan.status == crate::engine::PlanStatus::Planned {
            tracing::info!("[plan] Recovered pending plan from session history for {agent_id}");
            return Some(plan);
        }
        // Most recent plan is not "planned" — no pending plan
        return None;
    }
    None
}

/// Every decision on a plan — approve, reject, edit — reads and writes its
/// saved state under this lock, so each is made once, on the state as kept.
static PLAN_DECISIONS: Mutex<()> = Mutex::const_new(());

pub(crate) async fn approve_plan_handler(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<PlanActionRequest>,
) -> impl IntoResponse {
    let root = resolve_request_root(&req.project_root);
    let session_id = req.session_id.clone();
    let sid = session_id.as_deref().unwrap_or("default").to_string();
    let Ok(agent) = state
        .manager
        .get_or_create_session_agent(&sid, &root, &req.agent_id)
        .await
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Agent not found" })),
        )
            .into_response();
    };
    let Some((plan, held, stamp)) = approve_plan(&state.manager, &root, &req.agent_id, session_id.as_deref()).await
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "No pending plan" })),
        )
            .into_response();
    };

    // The plan's run takes its place in the turn line now, ahead of the
    // background-task ends held while the plan waited and any told later.
    let (_, place) = super::helpers::take_turn_place(state.manager.session_turn(&sid));
    say_of_plan(
        &state,
        (&req.agent_id, "user", &req.agent_id),
        "Plan approved. Starting execution.",
        (session_id.as_deref(), &stamp),
    )
    .await;

    let agent_id = req.agent_id.clone();
    tokio::spawn(run_approved_plan_task(
        state.clone(),
        agent,
        plan,
        root,
        req.agent_id,
        session_id,
        (place, stamp),
    ));
    crate::server::tasks::tell_all(&state, &sid, &agent_id, held);

    Json(serde_json::json!({ "status": "approved" })).into_response()
}

/// Approve the plan `agent_id` waits on: its saved state becomes Approved
/// before anything is queued, under the decisions' lock — a second approval
/// finds no plan waiting. The plan, the ends held behind it, and its place.
async fn approve_plan(
    manager: &Arc<AgentManager>,
    root: &Path,
    agent_id: &str,
    session_id: Option<&str>,
) -> Option<(Plan, Vec<String>, Stamp)> {
    let _decision = PLAN_DECISIONS.lock().await;
    let sid = session_id.unwrap_or("default");
    let (mut plan, held) = take_plan(manager, root, agent_id, session_id).await?;
    let stamp = plan_stamp(manager, sid, agent_id);
    plan.status = PlanStatus::Approved;
    persist_plan_message(manager, root, (sid, &stamp), agent_id, &plan).await;
    Some((plan, held, stamp))
}

/// The plan for the person's decision and the ends held behind it. After a
/// restart, once the person moved on, or when the plan was kept under
/// another root, the plan comes from the session's history; whatever the
/// agent's plans in the session still held is let go with it.
async fn take_plan(
    manager: &AgentManager,
    root: &Path,
    agent_id: &str,
    session_id: Option<&str>,
) -> Option<(Plan, Vec<String>)> {
    let root_str = root.to_string_lossy();
    if let Some(pending) = manager.take_pending_plan(&root_str, agent_id, session_id).await {
        return Some((pending.plan, pending.held));
    }
    let plan = recover_plan_from_session(manager, agent_id, session_id).await?;
    let held = manager.drop_pending_plans(session_id.unwrap_or("default"), agent_id).await;
    Some((plan, held))
}

/// Drive an approved plan from "Approved" through execution to "Completed".
/// Spawned by `approve_plan_handler` so the HTTP response returns immediately.
async fn run_approved_plan_task(
    state: Arc<ServerState>,
    agent: Arc<Mutex<AgentEngine>>,
    plan: Plan,
    root: PathBuf,
    agent_id: String,
    session_id: Option<String>,
    (place, stamp): (super::helpers::TurnSlot, Stamp),
) {
    let _turn = place.await;
    let mut engine = agent.lock().await;
    let manager = state.manager.clone();
    let events_tx = state.events_tx.clone();
    let sid_default = session_id.as_deref().unwrap_or("default").to_string();
    // The plan runs for whoever's session it is in, as the turn that made it did.
    let judged = match super::policy::session_turn(&state, &sid_default).await {
        Ok(judged) => judged,
        Err(why) => {
            super::policy::keep_refusal(&state, &sid_default, &agent_id, why).await;
            return;
        }
    };
    judged.type_engine(&state, &sid_default, &mut engine);

    // Where it runs, kept before anything of the run is written: in a day's
    // session its rows are the place it was made in (`turn_place::keep_in_day`).
    let place = plan_place(&manager, &sid_default, &stamp);
    let _place = super::turn_place::keep_in_day(&manager, &sid_default, &place);
    // Plan execution only calls run_agent_loop (no skill dispatch); ctx.policy
    // is consulted only for the place's skill; the engine's spec is typed
    // above for a person's session.
    let ctx = ChatRunCtx {
        state: state.clone(),
        manager: manager.clone(),
        events_tx: events_tx.clone(),
        root: root.clone(),
        agent_id: agent_id.clone(),
        session_id: session_id.clone(),
        clean_msg: String::new(),
        images: Vec::new(),
        policy: super::policy::turn_policy(super::policy::TurnBy::InSession(&judged)),
        sender: None,
        via: None,
        start: super::TurnStart::Engine,
        place,
        turn: Default::default(),
    };
    // Its run is a turn of its own: nothing the turn that made the plan
    // left (its last words) is shown as this run's. It continues the person's
    // session, so it is set up as that session's chat turns are: the session
    // on the tools, the live state, the member's seat and model, the
    // session's withheld tools — on a rebuilt engine too
    // (`tests/system/turn_entrance.rs`).
    engine
        .open_session_turn(SessionTurn {
            manager: &manager,
            session: session_id.as_deref(),
            settings: Default::default(),
            session_on_tools: SessionOnTools::Bound,
            live_state: LiveState::Read,
            model: ModelStep::ChosenByTheDoor,
            seat: super::handler::turn_seat(&ctx).await,
        })
        .await;
    super::handler::choose_members_model(&mut engine, &ctx).await;
    let task = format!("Execute the approved plan: {}", plan.summary);
    engine.hold_plan(plan);
    // The approved state was kept when it was approved; the page hears it now.
    let approved_snapshot = engine.plan().cloned().unwrap();
    engine.persist_and_emit_plan(approved_snapshot).await;

    // The run reads as the engine's, not as the turn that made the plan did.
    ctx.start.stand_for_reads(&mut engine);
    let ended = run_plan_in_place(&ctx, &mut engine, task).await;
    complete_plan(&mut engine, &manager, &root, (&sid_default, &agent_id, &stamp), ended).await;
    engine.end_turn();

    let run_id = engine.last_run_id.clone();
    super::runtime::close_turn(&state, agent_id, session_id, run_id).await;
}

/// The plan runs in the place its session's turns stand in: the app's
/// tools and folder, as the turn that made the plan had them.
/// Its thread is brought up to what that place may be given first: the
/// engine's cached thread may have been read for another place.
/// Only a day's session is read again: elsewhere every turn of a session
/// stands in one place, and the plan runs on the thread it was made on.
/// How the run ended.
async fn run_plan_in_place(ctx: &ChatRunCtx, engine: &mut AgentEngine, task: String) -> RunEnd {
    let day = ctx.session_id.as_deref().is_some_and(crate::state_fs::day_session::is_day_session);
    if day {
        super::thread::sync(engine, ctx).await;
    }
    super::turn_place::bind_turn_place(engine, ctx).await;
    let ended = run_plan_execution(ctx, engine, task).await;
    super::turn_place::leave_turn_place(engine);
    ended
}

/// Mark the plan as completed — failed when its run failed, planned again
/// when the person stopped it — and rewrite the persisted plan message. The run's end may already have
/// settled a done checklist to Completed (`settle_finished_plan`); the saved
/// message still needs the update.
async fn complete_plan(
    engine: &mut AgentEngine,
    manager: &Arc<AgentManager>,
    root: &Path,
    (sid, agent_id, stamp): (&str, &str, &Stamp),
    ended: RunEnd,
) {
    let Some(mut finished) = engine.plan().cloned() else {
        return;
    };
    let Some(status) = finished_status(&finished.status, ended) else {
        return;
    };
    finished.status = status;
    engine.persist_and_emit_plan(finished.clone()).await;
    persist_plan_message(manager, root, (sid, stamp), agent_id, &finished).await;
}

/// The state a plan in `status` ends its run in: Completed; Failed when the
/// run failed; Planned again when the person stopped it, so it can be
/// approved again (a checklist already settled done stays Completed).
/// `None` for a plan its run does not settle.
fn finished_status(status: &PlanStatus, ended: RunEnd) -> Option<PlanStatus> {
    if !matches!(status, PlanStatus::Executing | PlanStatus::Approved | PlanStatus::Completed) {
        return None;
    }
    Some(match ended {
        RunEnd::Ran => PlanStatus::Completed,
        RunEnd::Stopped if *status == PlanStatus::Completed => PlanStatus::Completed,
        RunEnd::Stopped => PlanStatus::Planned,
        RunEnd::Failed => PlanStatus::Failed,
    })
}

/// Keep a plan's new state as the latest `{type:"plan", plan:...}` row of
/// the session, appended: `recover_plan_from_session` reads the newest one,
/// so the plan stays aligned with the in-memory state across restarts.
/// Written in the plan's own place (`plan_stamp`).
async fn persist_plan_message(
    manager: &AgentManager,
    root: &Path,
    (session_id, stamp): (&str, &Stamp),
    agent_id: &str,
    plan: &Plan,
) {
    let plan_json = serde_json::json!({ "type": "plan", "plan": plan });
    let place = stamp.clone();
    let msg = crate::state_fs::sessions::ChatMsg {
        run_id: None,
        via: None,
        via_note: None,
        agent_id: agent_id.to_string(),
        from_id: agent_id.to_string(),
        to_id: "user".to_string(),
        content: plan_json.to_string(),
        timestamp: crate::util::now_ts_secs(),
        is_observation: false,
        client_id: None,
        failed: false,
        images: Vec::new(),
        place,
        heard: false,
        side: None,
        offers: Vec::new(),
        card: None,
    };
    manager.add_chat_message(root, session_id, &msg).await;
}

pub(crate) async fn reject_plan_handler(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<PlanActionRequest>,
) -> impl IntoResponse {
    let root = resolve_request_root(&req.project_root);
    let _decision = PLAN_DECISIONS.lock().await;
    let Some((mut rejected_plan, held)) =
        take_plan(&state.manager, &root, &req.agent_id, req.session_id.as_deref()).await
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "No pending plan" })),
        )
            .into_response();
    };
    let stamp = plan_stamp(&state.manager, req.session_id.as_deref().unwrap_or("default"), &req.agent_id);
    rejected_plan.status = crate::engine::PlanStatus::Rejected;
    send_plan_update(&state, req.agent_id.clone(), rejected_plan.clone(), req.session_id.clone());

    // Persist rejection so recover_plan_from_session sees the updated status
    // on reload and doesn't resurface the old "planned" buttons.
    let plan_json = serde_json::json!({ "type": "plan", "plan": rejected_plan });
    say_of_plan(
        &state,
        (&req.agent_id, &req.agent_id, "user"),
        &plan_json.to_string(),
        (req.session_id.as_deref(), &stamp),
    )
    .await;
    crate::server::tasks::tell_all(
        &state,
        req.session_id.as_deref().unwrap_or("default"),
        &req.agent_id,
        held,
    );

    Json(serde_json::json!({ "status": "rejected" })).into_response()
}

pub(crate) async fn edit_plan_handler(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<EditPlanRequest>,
) -> impl IntoResponse {
    let root = resolve_request_root(&req.project_root);
    let root_str = root.to_string_lossy().to_string();
    let session_id = req.session_id.clone();
    let agent_id = req.agent_id.clone();
    let _decision = PLAN_DECISIONS.lock().await;

    // Resolve the plan: in-memory first, then session-history fallback.
    // After daemon restart the in-memory map is empty — recover from disk,
    // apply the edit, and re-insert so subsequent approve/reject calls
    // observe the edited plan.
    let plan = match state
        .manager
        .edit_pending_plan(&root_str, &agent_id, session_id.as_deref(), &req.text)
        .await
    {
        Some(p) => p,
        None => {
            let Some(mut plan) =
                recover_plan_from_session(&state.manager, &agent_id, session_id.as_deref()).await
            else {
                return (
                    StatusCode::NOT_FOUND,
                    Json(serde_json::json!({"error": "No pending plan"})),
                )
                    .into_response();
            };
            plan.set_plan_text(&req.text);
            state
                .manager
                .set_pending_plan(&root_str, &agent_id, session_id.as_deref(), plan.clone())
                .await;
            plan
        }
    };

    // Persist the edited plan as the latest plan message. Without this,
    // an edit made before approval is lost across daemon restart —
    // recovery would resurface the pre-edit plan from session history.
    let sid = session_id.as_deref().unwrap_or("default");
    let stamp = plan_stamp(&state.manager, sid, &agent_id);
    persist_plan_message(&state.manager, &root, (sid, &stamp), &agent_id, &plan).await;
    send_plan_update(&state, agent_id, plan, session_id);

    (StatusCode::OK, Json(serde_json::json!({"ok": true}))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager() -> Arc<AgentManager> {
        let empty = || Arc::new(crate::engine::test_registries::Empty);
        AgentManager::new(crate::config::Config::default(), None, empty(), empty(), empty(), crate::engine::InterfaceMode::Web).0
    }

    fn plan(summary: &str, status: PlanStatus) -> Plan {
        Plan { summary: summary.into(), status, plan_text: String::new(), items: Vec::new() }
    }

    async fn keep(manager: &AgentManager, sid: &str, agent: &str, plan: &Plan) {
        persist_plan_message(manager, Path::new("/p"), (sid, &None), agent, plan).await;
    }

    /// A plan is found by its issuer: in a shared session one member's
    /// action never lands on another member's plan.
    #[tokio::test]
    async fn a_plan_is_found_by_the_member_that_issued_it() {
        let manager = manager();
        let sid = "sess-1790000301-91a40001";
        keep(&manager, sid, "ling", &plan("Ling's", PlanStatus::Planned)).await;
        keep(&manager, sid, "coder", &plan("Coder's", PlanStatus::Completed)).await;
        let found = recover_plan_from_session(&manager, "ling", Some(sid)).await;
        assert_eq!(found.map(|p| p.summary).as_deref(), Some("Ling's"));
        assert!(recover_plan_from_session(&manager, "coder", Some(sid)).await.is_none());
    }

    /// Approval is once-only: the saved state is Approved as soon as it is
    /// approved, before its run gets the turn, so a second approval finds no
    /// plan waiting — in memory or on disk.
    #[tokio::test]
    async fn a_plan_is_approved_once() {
        let manager = manager();
        let sid = "sess-1790000302-91a40002";
        let waiting = plan("Build it", PlanStatus::Planned);
        keep(&manager, sid, "ling", &waiting).await;
        manager.set_pending_plan("/p", "ling", Some(sid), waiting).await;
        let first = approve_plan(&manager, Path::new("/p"), "ling", Some(sid)).await;
        assert_eq!(first.map(|(p, _, _)| p.status), Some(PlanStatus::Approved));
        assert!(approve_plan(&manager, Path::new("/p"), "ling", Some(sid)).await.is_none(), "approved twice");
    }

    /// A run that failed leaves its plan failed, never completed.
    #[test]
    fn a_failed_run_leaves_its_plan_failed() {
        assert_eq!(finished_status(&PlanStatus::Executing, RunEnd::Ran), Some(PlanStatus::Completed));
        assert_eq!(finished_status(&PlanStatus::Approved, RunEnd::Failed), Some(PlanStatus::Failed));
        assert_eq!(finished_status(&PlanStatus::Executing, RunEnd::Failed), Some(PlanStatus::Failed));
        assert_eq!(finished_status(&PlanStatus::Rejected, RunEnd::Failed), None);
    }

    /// A run the person stopped puts its plan back to planned, to be
    /// approved again; a run that failed leaves it failed.
    #[test]
    fn a_stopped_run_puts_its_plan_back_to_planned() {
        let stopped = anyhow::anyhow!("run cancelled");
        let broke = anyhow::anyhow!("provider error");
        assert_eq!(run_end::<()>(&Err(stopped)), RunEnd::Stopped);
        assert_eq!(run_end::<()>(&Err(broke)), RunEnd::Failed);
        assert_eq!(finished_status(&PlanStatus::Executing, RunEnd::Stopped), Some(PlanStatus::Planned));
        assert_eq!(finished_status(&PlanStatus::Approved, RunEnd::Stopped), Some(PlanStatus::Planned));
        assert_eq!(finished_status(&PlanStatus::Completed, RunEnd::Stopped), Some(PlanStatus::Completed));
    }
}
