use crate::server::chat::helpers::{emit_outcome_event, say};
use crate::server::ServerEvent;

use super::plan_flow::{run_plan_dispatch, run_plan_execution, wait_on_plan};
use super::runtime::{
    push_user_turn_with_recall, run_loop_with_tracking, send_thinking_status, wire,
};
use super::ChatRunCtx;

/// Dispatch the structured (auto) mode agent loop.
pub(super) async fn run_structured_loop(ctx: &ChatRunCtx, engine: &mut crate::engine::AgentEngine) {
    // Vision gate: reject images if the model doesn't support vision.
    if !ctx.images.is_empty() {
        let has_vision = engine
            .model_manager
            .has_vision(&engine.model_id)
            .await
            .unwrap_or(false);
        if !has_vision {
            // Say what this machine actually has, not a list of models the
            // user may not run. An empty list is its own answer.
            let mut able = Vec::new();
            for id in engine.model_manager.model_ids() {
                if engine.model_manager.has_vision(&id).await.unwrap_or(false) {
                    able.push(id);
                }
            }
            let err_msg = if able.is_empty() {
                format!(
                    "`{}` cannot read images, and no model here can. Connect a \
                     ChatGPT account in Settings for one that sees, say what is \
                     in the picture and I will work from that, or tag the model \
                     `vision` in your config if you know it can.",
                    engine.model_id
                )
            } else {
                format!(
                    "`{}` cannot read images. These can: {}.",
                    engine.model_id,
                    able.join(", ")
                )
            };
            say(ctx, &err_msg, None).await;
            let _ = ctx.events_tx.send(ServerEvent::StateUpdated);
            return;
        }
    }

    send_thinking_status(ctx, "Thinking").await;
    // Drop a stale "planned" plan from a previous plan-mode run so it doesn't
    // block execution of the new structured loop.
    engine.drop_planned_plan();
    release_plan_on_move_on(ctx).await;
    // A kickoff that offers silence streams nothing: the reply is shown
    // whole, or — when it is SILENT — not at all; its caller keeps it.
    let held = ctx.start.holds_its_reply();
    let mut run = crate::engine::turn_place::RunSetup::task(ctx.told().trim())
        .reply_held(held)
        .task_kept(ctx.start.keeps_its_kickoff())
        .keeps_words_over_a_silence(ctx.start.keeps_words_over_a_silence())
        .second_ask(ctx.start.origin().second_ask())
        .streamed(!held);
    if !ctx.images.is_empty() {
        run = run.images(ctx.images.clone());
    }
    engine.begin_run(run);
    push_user_turn_with_recall(ctx, engine).await;

    wire(ctx, engine);
    let outcome = run_loop_with_tracking(ctx, engine, "chat:structured-loop").await;

    // Agent requested plan mode — re-dispatch using existing plan machinery.
    if let Ok(ref asked @ crate::engine::AgentOutcome::PlanModeRequested { .. }) = outcome {
        // This run ends here; planning runs as a run of its own, on the
        // message's task (`run_plan_dispatch`).
        emit_outcome_event(ctx, asked, engine.last_run_id.as_deref()).await;
        run_plan_dispatch(ctx, engine).await;
        return;
    }

    // Agent created a plan that needs approval.
    if let Ok(ref out @ crate::engine::AgentOutcome::Plan(ref plan)) = outcome {
        wait_on_plan(ctx, out, plan, engine.last_run_id.as_deref()).await;
        let _ = ctx.events_tx.send(ServerEvent::StateUpdated);
        return;
    }

    // Agent plan was approved inline — start execution immediately.
    if let Ok(crate::engine::AgentOutcome::PlanApproved(ref plan)) = outcome {
        // The engine keeps no text of a run that ends in a plan: said here,
        // so the live words become a row.
        if let Some(text) = engine.last_assistant_text.as_deref().filter(|t| !t.is_empty()) {
            say(ctx, text, engine.last_run_id.as_deref()).await;
        }
        emit_outcome_event(
            ctx,
            outcome.as_ref().unwrap(),
            engine.last_run_id.as_deref(),
        )
        .await;
        engine.hold_plan(plan.clone());
        let task = engine
            .get_task()
            .unwrap_or_else(|| format!("Execute the approved plan: {}", plan.summary));
        run_plan_execution(ctx, engine, task).await;
        return;
    }

    if let Ok(outcome) = &outcome {
        emit_outcome_event(ctx, outcome, engine.last_run_id.as_deref()).await;
        // persist_assistant_message() (engine/context.rs) already emits
        // AgentEvent::Message which the bridge converts to ServerEvent::Message.
        // Emitting one here would duplicate the assistant response for WebRTC consumers.
    } else if let Err(err) = outcome {
        super::helpers::end_failed_turn(ctx, engine.last_run_id.as_deref(), &err).await;
    }
    let _ = ctx.events_tx.send(ServerEvent::StateUpdated);
}

/// The person wrote on without deciding the agent's plan: the task ends held
/// behind it are told after this turn. The plan card still decides the plan,
/// from the session's history. A told end (`system`) is no moving on.
async fn release_plan_on_move_on(ctx: &ChatRunCtx) {
    // A look beside a talk (its kickoff no row) is nobody writing on either.
    if ctx.sender.as_deref() == Some("system") || !ctx.start.keeps_its_kickoff() {
        return;
    }
    let session = ctx.session_id.as_deref().unwrap_or("default");
    let held = ctx.manager.drop_pending_plans(session, &ctx.agent_id).await;
    crate::server::tasks::tell_all(&ctx.state, session, &ctx.agent_id, held);
}
