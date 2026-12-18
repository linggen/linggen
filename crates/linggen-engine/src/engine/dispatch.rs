use super::types::*;
use crate::engine::actions::ModelAction;
use crate::engine::render::render_tool_result;
use crate::engine::tools::{self, ToolCall};
use crate::message::ChatMessage;
use std::collections::HashSet;
use std::sync::Arc;
use tracing::{debug, info};

/// Run one delegation to its end on a runtime of its own, on the calling
/// (blocking-pool) thread. Returns when the run ends: the runtime is shut
/// down without waiting on blocking work the run left behind — a background
/// subagent it started runs on one of those threads, and dropping the
/// runtime would hold this run's end (and its own tracker's notice) until
/// that grandchild ends too.
fn on_own_runtime<T>(
    run: impl std::future::Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<T> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| anyhow::anyhow!("failed to create delegation runtime: {}", e))?;
    let out = rt.block_on(run);
    rt.shutdown_background();
    out
}

impl AgentEngine {
    /// Handle a batch of consecutive `Task` (delegation) actions.
    /// Returns `Some(outcome)` if the loop should exit early.
    pub(crate) async fn handle_delegation_batch(
        &mut self,
        batch: Vec<ToolUse>,
        allowed_tools: &Option<HashSet<String>>,
        messages: &mut Vec<ChatMessage>,
        session_id: Option<&str>,
    ) -> Option<AgentOutcome> {
        use crate::engine::agent::AgentManager;

        // Each call's id, by its place in the batch.
        let ids: Vec<Option<String>> = batch.iter().map(|u| u.id.clone()).collect();
        let tc_id_for = |idx: usize| -> Option<String> { ids.get(idx).cloned().flatten() };
        let tool_msg = |this: &Self, content: String, idx: usize| -> ChatMessage {
            this.tool_result_msg_for(content, &tc_id_for(idx), "Task")
        };

        // Parse TaskArgs from each action, tracking original index.
        let mut delegation_args: Vec<(usize, tools::TaskArgs)> = Vec::new();
        for (i, action) in batch.into_iter().map(|u| u.action).enumerate() {
            let normalized = tools::normalize_tool_args(&action.tool, action.args.clone());
            match serde_json::from_value::<tools::TaskArgs>(normalized) {
                Ok(da) => delegation_args.push((i, da)),
                Err(e) => {
                    messages.push(tool_msg(
                        self,
                        self.prompt_store.render_or_fallback(
                            crate::prompts::keys::INVALID_TASK_ARGS,
                            &[("error", &e.to_string())],
                        ),
                        i,
                    ));
                }
            }
        }

        if delegation_args.is_empty() {
            return None;
        }

        if let Err(reason) = self.refresh_live_authority().await {
            for (i, da) in &delegation_args {
                let rendered = format!(
                    "tool_error: tool=Task target={} error={}",
                    da.target_agent_id, reason
                );
                messages.push(tool_msg(self, format!("Tool Task: {reason}"), *i));
                self.upsert_observation("error", "Task", rendered);
            }
            return None;
        }

        // Permission check (once for the whole batch).
        if let Some(allowed) = allowed_tools {
            if !self.is_tool_allowed(allowed, "Task") {
                for (i, da) in &delegation_args {
                    messages.push(tool_msg(
                        self,
                        self.prompt_store.render_or_fallback(
                            crate::prompts::keys::DELEGATION_BLOCKED,
                            &[("target", &da.target_agent_id)],
                        ),
                        *i,
                    ));
                }
                return None;
            }
        }

        // Validate all delegations and collect spawn params.
        struct DelegationSpawn {
            action_idx: usize,
            manager: Arc<AgentManager>,
            caller_id: String,
            /// The model the parent's turn runs on now, and the one the call
            /// named (checked here): what the child starts with.
            model: crate::engine::model_choice::ChildModel,
            target_agent_id: String,
            task: String,
            parent_run_id: Option<String>,
            depth: usize,
            max_depth: usize,
            session_id: Option<String>,
            place: Option<crate::engine::turn_place::TurnPlace>,
            policy: Option<crate::engine::session_policy::SessionPolicy>,
            allowed_tools: Option<HashSet<String>>,
            path_modes: Vec<crate::engine::permission::PathMode>,
            interactive: bool,
            work: Option<crate::engine::session_spec::Work>,
            ceiling: Option<crate::engine::permission::PermissionMode>,
            read_origin: crate::engine::permission::ReadOrigin,
            beside_app: Option<Vec<std::path::PathBuf>>,
            live_authority: Option<crate::engine::session_policy::AuthorityCheck>,
            background: bool,
            started: Option<tokio::sync::oneshot::Sender<String>>,
        }
        let mut spawns: Vec<DelegationSpawn> = Vec::new();

        for (i, da) in delegation_args {
            let checked = self
                .tools
                .builtins
                .validate_delegation(&da)
                .and_then(|ok| Ok((ok, self.task_model(da.model.as_deref())?)));
            match checked {
                Ok(((manager, caller_id), named)) => {
                    spawns.push(DelegationSpawn {
                        action_idx: i,
                        manager,
                        caller_id,
                        model: crate::engine::model_choice::ChildModel {
                            parent: self.model_id.clone(),
                            named,
                        },
                        target_agent_id: da.target_agent_id,
                        task: da.task,
                        parent_run_id: self.run_id.clone(),
                        depth: self.tools.builtins.delegation_depth(),
                        max_depth: self.tools.builtins.max_delegation_depth(),
                        session_id: self.tools.builtins.session_id.clone(),
                        place: (*self.tools.builtins.turn_place).clone(),
                        policy: self.tools.builtins.session_policy.clone(),
                        allowed_tools: self.tools_for_a_subagent(allowed_tools),
                        path_modes: self.session_permissions.path_modes.clone(),
                        interactive: self.session_permissions.interactive,
                        work: self.tools.builtins.parent_work,
                        ceiling: self.tools.builtins.parent_ceiling,
                        read_origin: self.child_read_origin(),
                        beside_app: self.app_a_subagent_works_beside(),
                        live_authority: self.live_authority.clone(),
                        background: da.run_in_background,
                        started: None,
                    });
                }
                Err(e) => {
                    messages.push(tool_msg(
                        self,
                        self.prompt_store.render_or_fallback(
                            crate::prompts::keys::DELEGATION_VALIDATION_FAILED,
                            &[("target", &da.target_agent_id), ("error", &e.to_string())],
                        ),
                        i,
                    ));
                    let rendered = format!(
                        "tool_error: tool=Task target={} error={}",
                        da.target_agent_id, e
                    );
                    self.upsert_observation("error", "Task", rendered);
                }
            }
        }

        if spawns.is_empty() {
            return None;
        }

        let ws_root = self.cfg.ws_root.clone();
        let ask_bridge = self.tools.ask_user_bridge().cloned();

        // Each delegation runs in its own current-thread tokio runtime on a
        // blocking-pool thread, not `tokio::spawn` on the parent runtime:
        // the `run_delegation -> run_agent_loop` future holds a non-`Send`
        // temporary across an `.await` somewhere, and identifying it would
        // require bisecting every reachable await site. Until that audit
        // (see deferred task #12), the per-call runtime is the workaround.
        let mut foreground = Vec::new();
        for mut spawn in spawns.into_iter() {
            if !spawn.background {
                foreground.push(spawn);
                continue;
            }
            // Beside the chat: the subagent runs on its own thread like any
            // delegation, the call returns now, its end comes as a turn.
            let (started_tx, started_rx) = tokio::sync::oneshot::channel();
            spawn.started = Some(started_tx);
            let (idx, manager, caller, target, task_text) = (
                spawn.action_idx,
                spawn.manager.clone(),
                spawn.caller_id.clone(),
                spawn.target_agent_id.clone(),
                spawn.task.clone(),
            );
            let session = spawn.session_id.clone().unwrap_or_default();
            let child_owner = spawn.depth > 0;
            let owner = if child_owner {
                spawn.parent_run_id.clone()
            } else {
                Some(caller.clone())
            };
            let (ws, bridge) = (ws_root.clone(), ask_bridge.clone());
            let handle = tokio::task::spawn_blocking(move || {
                on_own_runtime(tools::run_delegation(
                    spawn.manager,
                    ws,
                    spawn.caller_id,
                    spawn.model,
                    spawn.target_agent_id,
                    spawn.task,
                    spawn.parent_run_id,
                    spawn.depth,
                    spawn.max_depth,
                    bridge,
                    spawn.session_id,
                    spawn.place,
                    spawn.policy,
                    spawn.allowed_tools,
                    spawn.path_modes,
                    spawn.interactive,
                    (
                        spawn.work,
                        spawn.ceiling,
                        spawn.read_origin,
                        spawn.beside_app,
                    ),
                    spawn.live_authority,
                    true,
                    spawn.started,
                ))
            });
            let run = async move {
                match handle.await {
                    Ok(Ok(result)) => Ok(render_tool_result(&result)),
                    Ok(Err(error)) => Err(error),
                    Err(join) => Err(anyhow::anyhow!("background subagent panicked: {join}")),
                }
            };
            let task = crate::engine::background::track_subagent(
                &manager,
                &session,
                &caller,
                &target,
                owner.as_deref(),
                child_owner,
                self.run_id.as_deref(),
                &task_text,
                started_rx,
                run,
            )
            .await;
            let rendered = format!(
                "Started background subagent {target} as task {}. It runs beside the chat; you will be told \
                 in a new turn when it ends. Check it with TaskOutput, stop it with TaskStop.",
                task.id
            );
            let _ = self
                .persist_observation("Task", &rendered, false, session_id)
                .await;
            messages.push(tool_msg(
                self,
                self.observation_text("tool", &format!("Task({target})"), &rendered),
                idx,
            ));
            self.upsert_observation("tool", "Task", rendered);
        }
        // A foreground subagent runs as its own task, so Steer can hand it
        // to the background still running (`foreground_task.rs`).
        let mut running = Vec::new();
        for spawn in foreground.into_iter() {
            let (ws, bridge) = (ws_root.clone(), ask_bridge.clone());
            let (started_tx, started_rx) = tokio::sync::oneshot::channel();
            let (idx, target, task_text) = (
                spawn.action_idx,
                spawn.target_agent_id.clone(),
                spawn.task.clone(),
            );
            let handle = tokio::task::spawn_blocking(move || {
                on_own_runtime(tools::run_delegation(
                    spawn.manager,
                    ws,
                    spawn.caller_id,
                    spawn.model,
                    spawn.target_agent_id,
                    spawn.task,
                    spawn.parent_run_id,
                    spawn.depth,
                    spawn.max_depth,
                    bridge,
                    spawn.session_id,
                    spawn.place,
                    spawn.policy,
                    spawn.allowed_tools,
                    spawn.path_modes,
                    spawn.interactive,
                    (
                        spawn.work,
                        spawn.ceiling,
                        spawn.read_origin,
                        spawn.beside_app,
                    ),
                    spawn.live_authority,
                    false,
                    Some(started_tx),
                ))
            });
            running.push(super::foreground_task::ForegroundTask {
                idx,
                target,
                task_text,
                handle,
                started: started_rx,
            });
        }

        let results = match self.await_foreground_tasks(running).await {
            Some(results) => results,
            None => return Some(AgentOutcome::None),
        };
        let mut results = results;
        results.sort_by_key(|(idx, _, _)| *idx);

        // Merge results into messages.
        for (idx, target, result) in results {
            match result {
                Ok(tool_result) => {
                    let rendered = render_tool_result(&tool_result);
                    let _ = self
                        .persist_observation("Task", &rendered, false, session_id)
                        .await;
                    messages.push(tool_msg(
                        self,
                        self.observation_text("tool", &format!("Task({})", target), &rendered),
                        idx,
                    ));
                    self.upsert_observation("tool", "Task", rendered);
                }
                Err(e) => {
                    let rendered = format!("tool_error: tool=Task target={} error={}", target, e);
                    let _ = self
                        .persist_observation("Task", &rendered, true, session_id)
                        .await;
                    messages.push(tool_msg(
                        self,
                        self.prompt_store.render_or_fallback(
                            crate::prompts::keys::DELEGATION_FAILED,
                            &[("target", &target), ("error", &e.to_string())],
                        ),
                        idx,
                    ));
                    self.upsert_observation("error", "Task", rendered);
                }
            }
        }
        None
    }

    /// Handle a batch of parallelizable tool actions (read-only + non-conflicting writes).
    /// Returns `Some(outcome)` if the loop should exit early.
    pub(crate) async fn handle_parallel_batch(
        &mut self,
        batch: Vec<ToolUse>,
        state: &mut LoopState,
        session_id: Option<&str>,
    ) -> Option<AgentOutcome> {
        // Phase 1: pre-execute each tool sequentially (needs &mut self).
        let mut ready: Vec<(
            usize,
            ToolCall,
            ReadyExec,
            Option<crate::engine::permission::PermissionMode>,
            Option<crate::engine::session_policy::SessionPolicy>,
        )> = Vec::new();
        for (idx, ToolUse { action, id: tc_id }) in batch.into_iter().enumerate() {
            match self
                .pre_execute_tool(
                    action.tool,
                    action.args,
                    &state.allowed_tools,
                    &mut state.messages,
                    &mut state.tool_cache,
                    &mut state.read_paths,
                    &mut state.last_tool_sig,
                    &mut state.redundant_tool_streak,
                    session_id,
                    tc_id,
                )
                .await
            {
                PreExecOutcome::Blocked(LoopControl::Return(outcome)) => {
                    return Some(outcome);
                }
                PreExecOutcome::Blocked(LoopControl::Continue) => {}
                PreExecOutcome::Ready(call, exec) => {
                    ready.push((
                        idx,
                        call,
                        exec,
                        self.session_spec.ceiling,
                        self.session_spec.policy.clone(),
                    ));
                }
            }
        }
        if ready.is_empty() {
            return None;
        }

        // If a multi-tool batch ran async prompts/reviews during Phase 1, re-check
        // live authority before Phase 2 so earlier prepared calls cannot bypass a
        // mid-batch revocation or downgrade.
        let batch_revoked: Option<String> = if ready.len() > 1 && self.live_authority.is_some() {
            self.refresh_live_authority().await.err()
        } else {
            None
        };
        let current_ceiling = self.session_spec.ceiling;
        let current_policy = self.session_spec.policy.clone();

        // Phase 2: execute tools in parallel.
        // Each `tools.execute(call)` future internally `spawn_blocking`s its
        // sync tool body, so awaiting many in parallel naturally fans them
        // out across the blocking pool. WebSearch/WebFetch/AskUser run on
        // the runtime directly.

        let tool_futures = ready.into_iter().map(|(idx, call, exec, seen_ceiling, seen_policy)| {
            let tools = self.tools_for_call(&exec);
            let stale_err = if let Some(ref why) = batch_revoked {
                Some(format!("Tool {}: {why}", call.tool))
            } else if self.live_authority.is_some()
                && (seen_ceiling != current_ceiling || seen_policy != current_policy)
            {
                Some(format!("Tool {}: authority was reduced before execution", call.tool))
            } else {
                None
            };
            async move {
                let result = match stale_err {
                    Some(msg) => Err(anyhow::anyhow!(msg)),
                    None => tools.execute(call).await,
                };
                (idx, exec, result)
            }
        });
        let results: Vec<(usize, ReadyExec, anyhow::Result<tools::ToolResult>)> =
            futures_util::future::join_all(tool_futures).await;
        // Check after the batch: a tool in it may have changed a watched file.
        let prompt_stale = if let Some(cache) = &self.cached_system_prompt {
            let watch = cache.instruction_watch.clone();
            let scope = self.instruction_scope();
            tokio::task::spawn_blocking(move || watch.is_stale(&scope))
                .await
                .unwrap_or(false)
        } else {
            false
        };

        // If context files changed, build the system message again, the one
        // way it is built.
        if prompt_stale {
            debug!("Context files changed; rebuilding system prompt");
            self.rebuild_system_message(&mut state.messages, state.allowed_tools.as_ref());
        }

        // Phase 3: post-execute each result sequentially, checking cancellation.
        let mut results = results;
        results.sort_by_key(|(idx, _, _)| *idx);
        for (_idx, exec, result) in results {
            if self.is_cancelled().await {
                return Some(AgentOutcome::None);
            }
            match self
                .post_execute_tool(
                    exec,
                    result,
                    &mut state.messages,
                    &mut state.tool_cache,
                    &mut state.read_paths,
                    &mut state.empty_search_streak,
                    session_id,
                )
                .await
            {
                LoopControl::Return(outcome) => return Some(outcome),
                LoopControl::Continue => {}
            }
        }
        None
    }

    /// Dispatch a single non-delegation, non-parallel action.
    /// Returns `Some(outcome)` if the loop should exit early.
    pub(crate) async fn dispatch_sequential_action(
        &mut self,
        action: ModelAction,
        state: &mut LoopState,
        _actions_remaining: bool,
        session_id: Option<&str>,
        tc_id: Option<String>,
    ) -> Option<AgentOutcome> {
        // Handle plan-mode tools as special dispatches — but not one a live
        // voice is not given here: the gate refuses it as it does any other.
        let tool_name = match self.refused_to_the_voice(&action.tool, state.allowed_tools.as_ref()) {
            true => "",
            false => action.tool.as_str(),
        };
        match tool_name {
            "ExitPlanMode" => {
                if self.plan_mode {
                    tracing::info!("[plan] ExitPlanMode → submitting plan for review");
                    // Gather plan text from both the tool argument and the
                    // response text.  Some models (e.g. Gemini) stream the full
                    // plan as response content but only put a truncated version
                    // in the ExitPlanMode plan_text argument.  Pick whichever
                    // source is more complete so the PlanBlock shows the full plan.
                    let arg_text = action
                        .args
                        .get("plan_text")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| s.to_string())
                        .unwrap_or_default();
                    let response_text = crate::engine::actions::text_before_first_json(
                        &state.last_assistant_response,
                    );
                    let plan_text =
                        if !response_text.is_empty() && response_text.len() > arg_text.len() {
                            response_text
                        } else if !arg_text.is_empty() {
                            arg_text
                        } else {
                            response_text
                        };
                    if !plan_text.is_empty() {
                        self.last_assistant_text = Some(plan_text.clone());
                    }
                    // Legacy `items` (no longer advertised) still seed the checklist;
                    // without them finalize_plan_mode extracts it from the plan steps.
                    if let Some(items_arr) = action.args.get("items").and_then(|v| v.as_array()) {
                        let plan_items: Vec<PlanItem> =
                            items_arr.iter().map(PlanItem::from_json).collect();
                        if !plan_items.is_empty() {
                            // Store items so finalize_plan_mode picks them up.
                            let plan = self.plan.get_or_insert_with(|| Plan {
                                summary: String::new(),
                                status: PlanStatus::Planned,
                                plan_text: String::new(),
                                items: Vec::new(),
                            });
                            plan.items = plan_items;
                            tracing::info!(
                                "[plan] ExitPlanMode: merged {} items from args",
                                plan.items.len()
                            );
                        }
                    }
                    state.messages.push(
                        self.tool_result_msg_for(
                            self.prompt_store
                                .render_or_fallback(crate::prompts::keys::PLAN_SUBMITTED, &[]),
                            &tc_id,
                            "ExitPlanMode",
                        ),
                    );
                    let outcome = self.finalize_plan_mode(plan_text).await;
                    return Some(outcome);
                } else {
                    state.messages.push(self.tool_result_msg_for(
                        self.prompt_store.render_or_fallback(
                            crate::prompts::keys::EXIT_PLAN_MODE_OUTSIDE_PLAN,
                            &[],
                        ),
                        &tc_id,
                        "ExitPlanMode",
                    ));
                }
                return None;
            }
            "EnterPlanMode" => {
                let reason = action
                    .args
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                tracing::info!("[plan] EnterPlanMode: {:?}", reason);
                // If already in plan mode, treat as a no-op so the model
                // continues researching instead of exiting the loop.
                if self.plan_mode {
                    tracing::warn!(
                        "[plan] EnterPlanMode called while already in plan mode — ignoring"
                    );
                    state.messages.push(self.tool_result_msg_for(
                        "You are already in plan mode. Continue researching and produce your plan text directly — do not call EnterPlanMode again.".to_string(),
                        &tc_id, "EnterPlanMode",
                    ));
                    return None;
                }
                // Push tool result so native tool calling APIs see a matching response.
                state.messages.push(self.tool_result_msg_for(
                    "Entering plan mode.".to_string(),
                    &tc_id,
                    "EnterPlanMode",
                ));
                return Some(AgentOutcome::PlanModeRequested { reason });
            }
            "UpdatePlan" => {
                // Planning has no progress to track: the steps belong in the
                // plan ExitPlanMode submits. A model that calls it anyway
                // (text-protocol models can) is told so, and nothing shows.
                let planning = self.plan_mode
                    && self
                        .plan
                        .as_ref()
                        .is_none_or(|p| p.status == PlanStatus::Planned);
                if planning {
                    state.messages.push(self.tool_result_msg_for(
                        "UpdatePlan is not available while planning. Put the steps in the plan and submit it with ExitPlanMode.".to_string(),
                        &tc_id,
                        "UpdatePlan",
                    ));
                    return None;
                }
                let plan_text = action
                    .args
                    .get("plan_text")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let items = action
                    .args
                    .get("items")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                self.handle_update_plan_action(
                    plan_text,
                    items,
                    &mut state.messages,
                    session_id,
                    &tc_id,
                )
                .await;
                return None;
            }
            _ => {}
        }

        // Regular tool dispatch.
        match self
            .handle_tool_action(
                action.tool,
                action.args,
                &state.allowed_tools,
                &mut state.messages,
                &mut state.tool_cache,
                &mut state.read_paths,
                &mut state.last_tool_sig,
                &mut state.redundant_tool_streak,
                &mut state.empty_search_streak,
                &mut state.progress_rx,
                session_id,
                tc_id,
            )
            .await
        {
            LoopControl::Return(outcome) => Some(outcome),
            LoopControl::Continue => None,
        }
    }

    /// Handle an `update_plan` action from the model: convert task items into
    /// a Plan and emit a PlanUpdate event so the UI can display progress.
    async fn handle_update_plan_action(
        &mut self,
        explicit_plan_text: Option<String>,
        items: Vec<serde_json::Value>,
        messages: &mut Vec<ChatMessage>,
        session_id: Option<&str>,
        tc_id: &Option<String>,
    ) {
        let plan_items: Vec<PlanItem> = items.iter().map(PlanItem::from_json).collect();
        let plan_text =
            Plan::text_after_update(self.plan.as_ref(), explicit_plan_text, &plan_items);
        let summary = Self::extract_plan_summary(&plan_text);

        // Preserve pre-approval status — don't promote Planned to Executing.
        // During plan mode (self.plan is None), stay in Planned so the UI
        // doesn't flash Executing → Planned when ExitPlanMode fires.
        let status = if self.plan_mode && self.plan.is_none() {
            PlanStatus::Planned
        } else {
            self.plan
                .as_ref()
                .map(|p| p.status.clone())
                .filter(|s| *s == PlanStatus::Planned || *s == PlanStatus::Approved)
                .unwrap_or(PlanStatus::Executing)
        };
        info!(
            "[plan] UpdatePlan: plan_mode={} existing_status={:?} → new_status={:?}",
            self.plan_mode,
            self.plan.as_ref().map(|p| &p.status),
            status
        );
        let plan = Plan {
            summary,
            status,
            plan_text,
            items: plan_items,
        };
        self.persist_and_emit_plan(plan).await;

        let ack = self.prompt_store.render_or_fallback(
            crate::prompts::keys::PLAN_UPDATED,
            &[("count", &items.len().to_string())],
        );
        info!("[plan] UpdatePlan: {}", ack);

        // Push acknowledgement to model messages so it sees the feedback.
        messages.push(self.tool_result_msg_for(ack.clone(), tc_id, "UpdatePlan"));
        let _ = self
            .persist_observation("UpdatePlan", &ack, false, session_id)
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::on_own_runtime;
    use std::time::{Duration, Instant};

    /// A run that left a background child running on its runtime's blocking
    /// pool still ends when its own work does.
    #[test]
    fn a_delegation_ends_without_waiting_for_its_background_child() {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let begun = Instant::now();
        let out = on_own_runtime(async move {
            tokio::task::spawn_blocking(move || {
                let _ = wait.recv_timeout(Duration::from_secs(10));
            });
            Ok("parent done")
        });
        assert_eq!(out.unwrap(), "parent done");
        assert!(
            begun.elapsed() < Duration::from_secs(5),
            "the end waited on the child"
        );
        let _ = release.send(());
    }
}
