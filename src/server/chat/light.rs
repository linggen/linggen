//! A light turn in a session (`engine::light_turn`): the session's agent
//! answers a hidden ask in one line, or is silent — its soul, the chat's
//! recent tail, no tools. It waits behind a running turn and runs on the
//! member's model, as a full turn would; the ask itself is never kept.

use super::ChatRunCtx;
use crate::server::ServerState;
use std::sync::Arc;

/// How many of the thread's newest messages a light turn reads.
const TAIL_MESSAGES: usize = 6;

/// `agent`'s one line to `ask` in `session_id`, kept as its reply; `None`
/// when it was silent, the session is gone, or the call failed.
pub(crate) async fn reply_in_session(
    state: Arc<ServerState>,
    session_id: &str,
    agent: &str,
    ask: &str,
) -> Option<String> {
    reply(state, session_id, agent, ask, RunsOn::MembersModel).await
}

/// Ling's own line for an event (`server::ling_events::speak` alone): as
/// [`reply_in_session`], on the member's model when it can be used now, else
/// the first of the person's that can. `None` when none can.
pub(crate) async fn event_line(
    state: Arc<ServerState>,
    session_id: &str,
    agent: &str,
    ask: &str,
) -> Option<String> {
    reply(state, session_id, agent, ask, RunsOn::AnyUsable).await
}

/// Which model a light reply may run on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RunsOn {
    /// The member's, whatever comes of it.
    MembersModel,
    /// Any the person can use now, the member's first.
    AnyUsable,
}

async fn reply(
    state: Arc<ServerState>,
    session_id: &str,
    agent: &str,
    ask: &str,
    runs_on: RunsOn,
) -> Option<String> {
    let meta = state
        .manager
        .global_sessions
        .get_session_meta(session_id)
        .ok()??;
    let root = crate::util::resolve_path(std::path::Path::new(&meta.cwd));
    let engine = state
        .manager
        .get_or_create_session_agent(session_id, &root, agent)
        .await
        .ok()?;
    // One agent speaks at a time: the session's turn lock, then the engine.
    let _turn = state.manager.session_turn(session_id).lock_owned().await;
    let place = crate::engine::turn_place::TurnPlace::of_session(Some(&meta));
    let _mark = state.manager.global_sessions.running_places.mark(session_id, crate::engine::side::Side::Text, &place);
    let mut engine = engine.lock().await;
    let judged = super::policy::session_turn(&state, session_id).await.ok()?;
    judged.type_engine(&state, session_id, &mut engine);
    let ctx = ChatRunCtx {
        state: state.clone(),
        manager: state.manager.clone(),
        events_tx: state.events_tx.clone(),
        root,
        agent_id: agent.to_string(),
        session_id: Some(session_id.to_string()),
        clean_msg: String::new(),
        images: Vec::new(),
        policy: super::policy::turn_policy(super::policy::TurnBy::InSession(&judged)),
        sender: None,
        via: None,
        // Not a turn of hers: another agent's, answered as any is.
        start: super::TurnStart::Engine,
        place,
        turn: Default::default(),
    };
    ready(&ctx, &mut engine).await;
    if runs_on == RunsOn::AnyUsable && !run_on_a_usable_model(&mut engine, session_id).await {
        super::turn_place::leave_turn_place(&mut engine);
        return None;
    }
    let tail = super::thread::spoken_tail(&ctx, TAIL_MESSAGES).await;
    let reply = engine.light_reply(tail, ask, session_id).await;
    super::turn_place::leave_turn_place(&mut engine);
    match reply {
        Ok(line) => line,
        Err(e) => {
            super::helpers::announce_allowance_spent(
                &state.events_tx,
                agent,
                Some(session_id),
                &e.to_string(),
            );
            None
        }
    }
}

/// `agent`'s one line to `ask` in `session_id` now, without waiting for the
/// turn running there: it stands at the session's own place and reads only
/// what that place may be given, in `language` (the turn's, as a full turn
/// names it). Nothing is kept and nothing is judged: this is the model's
/// whole reply, and the caller decides what of it is said
/// (`resident::spoken::finalize_event`).
pub(crate) async fn reply_now(
    state: Arc<ServerState>,
    session_id: &str,
    agent: &str,
    (ask, language): (&str, Option<String>),
) -> Option<String> {
    let meta = state.manager.global_sessions.get_session_meta(session_id).ok()??;
    let root = crate::util::resolve_path(std::path::Path::new(&meta.cwd));
    let engine = state.manager.get_or_create_session_agent(session_id, &root, agent).await.ok()?;
    let mut engine = engine.lock().await;
    let judged = super::policy::session_turn(&state, session_id).await.ok()?;
    judged.type_engine(&state, session_id, &mut engine);
    let ctx = ChatRunCtx {
        state: state.clone(),
        manager: state.manager.clone(),
        events_tx: state.events_tx.clone(),
        root,
        agent_id: agent.to_string(),
        session_id: Some(session_id.to_string()),
        clean_msg: String::new(),
        images: Vec::new(),
        policy: super::policy::turn_policy(super::policy::TurnBy::InSession(&judged)),
        sender: None,
        via: None,
        // Not a turn of hers: another agent's, answered as any is.
        start: super::TurnStart::Engine,
        place: crate::engine::turn_place::TurnPlace::of_session(Some(&meta)),
        turn: Default::default(),
    };
    ready(&ctx, &mut engine).await;
    // The turn's language, as a full turn of hers has it: named by the caller.
    engine.begin_turn(crate::engine::turn_place::TurnSettings { language, ..Default::default() });
    let tail = super::thread::spoken_tail(&ctx, TAIL_MESSAGES).await;
    let line = engine.light_text(tail, ask, session_id).await;
    engine.end_turn();
    line.ok().flatten()
}

/// Whether the engine stands on a model that can answer now; when its own
/// cannot, it is moved for this line to the first that can.
async fn run_on_a_usable_model(engine: &mut crate::engine::AgentEngine, session_id: &str) -> bool {
    use crate::engine::model_choice::{resolve, Rule, OUTSIDE_A_TURN_MAY_SWITCH};
    let usable = usable_models(&engine.model_manager);
    let Some(first) = usable.first() else { return false };
    if usable.contains(&engine.model_id) {
        return true;
    }
    let by = engine.asked_by();
    let rule = Rule { asker: by.asker(), may_switch: OUTSIDE_A_TURN_MAY_SWITCH };
    let choice = resolve(&engine.model_manager, Some(first.as_str()), first, rule);
    engine.run_on(&choice, &format!("an event's line in '{session_id}'")).await;
    true
}

/// The models that can answer now, in the order one is offered: Linggen
/// Cloud's only while the account may spend on it.
pub(crate) fn usable_models(models: &crate::provider::models::ModelManager) -> Vec<String> {
    let cloud = crate::account::cloud_verdict_known() == crate::account::CloudVerdict::Usable;
    models
        .ready_in_order()
        .into_iter()
        .filter(|m| cloud || m.sign_in() != crate::config::SignIn::LinggenAccount)
        .map(|m| m.id.clone())
        .collect()
}

/// The engine as a turn of this member's would have it: live models, the
/// member's model, its seat, and its place.
async fn ready(ctx: &ChatRunCtx, engine: &mut crate::engine::AgentEngine) {
    engine.read_live_state(&ctx.manager).await;
    super::member_model::choose_members_model(engine, ctx).await;
    super::handler::seat_member(engine, ctx).await;
    super::turn_place::bind_turn_place(engine, ctx).await;
}
