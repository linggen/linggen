//! The door of `session_spec::hands`: a run's session passes into the hands of
//! the person who types in it, and back to the caller who goes on with it. The
//! rule is there; here it is asked with what runs now, and carried out — the
//! record, the grants and the engines together, under the session's turn lock.

use crate::engine::agent::AgentManager;
use crate::engine::permission::SessionPermissions;
use crate::engine::session_spec::hands::{self, Run};
use crate::engine::AgentEngine;
use crate::state_fs::sessions::SessionMeta;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Mutex;

/// Whether the run in `session` goes on, by the one rule a run's end is told
/// by (`mcp_agent::wait_ready`).
fn run_of(manager: &AgentManager, session: &str) -> Run {
    let runs = manager.run_store.list_runs(Some(session));
    let tasks = manager.background.list_session(session);
    let work = crate::server::api::sessions::running_work(&runs, &tasks);
    match crate::server::mcp_agent::wait_ready(&work, manager.has_pending_turn(session)) {
        true => Run::Over,
        false => Run::Going,
    }
}

/// The session `meta` as a line a person types in it now finds it, and
/// whether that line takes it over. Nothing is written: the turn does that
/// when it starts ([`take_over`]). What shows who answers there (the model
/// picker, the prompt export, the page's row) asks here too.
pub(crate) fn as_typed(manager: &AgentManager, meta: SessionMeta) -> (SessionMeta, bool) {
    let run = run_of(manager, &meta.id);
    typed_while(run, meta)
}

/// [`as_typed`] for a row of the session list: whether a run goes on is read
/// from its line of turns and its background work alone, as hundreds of rows
/// ask at each push. The row only shows; the door asks in full.
pub(crate) fn row_as_typed(manager: &AgentManager, meta: SessionMeta) -> SessionMeta {
    let tasks = || manager.background.list_session(&meta.id);
    let going = manager.has_pending_turn(&meta.id) || tasks().iter().any(|t| t.is_running());
    typed_while(if going { Run::Going } else { Run::Over }, meta).0
}

fn typed_while(run: Run, mut meta: SessionMeta) -> (SessionMeta, bool) {
    let takes = hands::typing_takes_over(&meta, run);
    if takes {
        hands::take(&mut meta);
    }
    (meta, takes)
}

/// The engine of a line that takes a run's session over: a new one when the
/// session changes hands now, else the one it was given.
pub(super) async fn engine_of_theirs(
    manager: &Arc<AgentManager>,
    (session, root): (&str, &PathBuf),
    agent_id: &str,
    given: Arc<Mutex<AgentEngine>>,
) -> anyhow::Result<Arc<Mutex<AgentEngine>>> {
    match take_over(manager, session).await? {
        true => {
            manager
                .get_or_create_session_agent(session, root, agent_id)
                .await
        }
        false => Ok(given),
    }
}

/// The person's turn starts in a run's session: it is theirs from here on. The
/// grants change before the record, so a stop between the two is mended by the
/// next typed line. True when it changed hands now — its engines are then new.
async fn take_over(manager: &AgentManager, session: &str) -> anyhow::Result<bool> {
    let store = &manager.global_sessions;
    let Some(meta) = store.get_session_meta(session)? else {
        return Ok(false);
    };
    if hands::is_held(&meta) {
        return Ok(false);
    }
    SessionPermissions::lay_the_runs_aside(&store.session_dir(session))?;
    store.edit(session, hands::take)?;
    manager.renew_session_engines(session).await;
    tracing::info!("[hands] {session} is the person's: Ling answers there");
    Ok(true)
}

/// The caller of a delegated run goes on with it: the session is the run's
/// again, with its own agent, tools and grants (first, as in [`take_over`]:
/// a run never goes on with what the person allowed). True when a person held it.
pub(crate) async fn give_back(manager: &AgentManager, session: &str) -> anyhow::Result<bool> {
    let store = &manager.global_sessions;
    let held = store
        .get_session_meta(session)?
        .is_some_and(|m| hands::is_held(&m));
    if !held {
        return Ok(false);
    }
    SessionPermissions::take_the_runs_up(&store.session_dir(session))?;
    if !store.edit(session, hands::give_back)? {
        return Ok(false);
    }
    manager.renew_session_engines(session).await;
    tracing::info!("[hands] {session} is its caller's again");
    Ok(true)
}
