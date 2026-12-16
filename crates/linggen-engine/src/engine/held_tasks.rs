//! A run that would end while its session still holds `active` tasks is told
//! once, as one more turn: close each, or set it back to todo / waiting with
//! a dated line (doc/memory-spec.md § Decided 2026-12-11: tasks, the Claim
//! bullet's "Stop reminder"). The engine's side of what the plugin's
//! `hooks/stop-tasks.sh` does for Claude Code and Codex.
//!
//! Memory decides which tasks are held and what the reminder says
//! (`task_get` with the host-only `held_by`, `ling_mem` `ops/tasks.rs`); the
//! engine only asks at the one point a run's loop would end
//! (`close_or_receive_run_messages`) and lets the model take one more step.
//! Each id is told once per engine, so the reminder never loops. The ask
//! never fails a run: a store that errs or is slow is logged and the run ends
//! as it would have.

use super::types::AgentEngine;
use crate::mcp_client::{qualify, registry, BUILTIN_MEMORY};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::time::Duration;
use tracing::warn;

/// How long the ask may hold the run's end.
const ASK_TIMEOUT: Duration = Duration::from_secs(5);

/// The reminder memory sent for `answer` (`task_get` with `held_by`), when it
/// names a task not yet in `told`; those ids join `told`. Nothing for an
/// error text, an answer with no tasks, or tasks all told before.
fn fresh_reminder(answer: &str, told: &mut HashSet<String>) -> Option<String> {
    let answer: Value = serde_json::from_str(answer).ok()?;
    let ids: Vec<&str> = answer["tasks"]
        .as_array()?
        .iter()
        .filter_map(|t| t["id"].as_str())
        .collect();
    let reminder = answer["reminder"].as_str().filter(|r| !r.is_empty())?;
    let fresh = ids.iter().any(|id| !told.contains(*id));
    told.extend(ids.iter().map(|id| id.to_string()));
    fresh.then(|| reminder.to_string())
}

impl AgentEngine {
    /// The reminder this run's session is owed as it ends: only for a
    /// delegated session's own top-level run (an `agent_run` — a subagent
    /// shares its parent's session id and holds nothing of its own), and
    /// never for a held (spoken) turn.
    pub(super) async fn held_tasks_reminder(&mut self) -> Option<String> {
        let builtins = &self.tools.builtins;
        if !builtins.delegated_session || builtins.delegation_depth() > 0 || self.reply_held {
            return None;
        }
        let session = builtins.session_id.clone()?;
        let tool = qualify(BUILTIN_MEMORY, "task_get");
        let call = registry().call(&tool, json!({ "held_by": session }));
        let answer = match tokio::time::timeout(ASK_TIMEOUT, call).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(e)) => {
                warn!("held tasks not asked: {e:#}");
                return None;
            }
            Err(_) => {
                warn!("held tasks not asked: memory did not answer");
                return None;
            }
        };
        fresh_reminder(&answer, &mut self.told_held_tasks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELD: &str = r#"{"total":1,"tasks":[{"id":"abc"}],"reminder":"You still hold these tasks as active"}"#;

    #[test]
    fn a_held_task_is_told_once() {
        let mut told = HashSet::new();
        assert_eq!(fresh_reminder(HELD, &mut told).as_deref(), Some("You still hold these tasks as active"));
        assert_eq!(fresh_reminder(HELD, &mut told), None, "never twice");
        let more = r#"{"tasks":[{"id":"abc"},{"id":"def"}],"reminder":"two"}"#;
        assert_eq!(fresh_reminder(more, &mut told).as_deref(), Some("two"), "a new id is told");
    }

    #[test]
    fn nothing_held_or_a_store_error_tells_nothing() {
        let mut told = HashSet::new();
        assert_eq!(fresh_reminder(r#"{"total":0,"tasks":[]}"#, &mut told), None);
        assert_eq!(fresh_reminder("error: memory is down", &mut told), None);
        assert_eq!(fresh_reminder("", &mut told), None);
        assert!(told.is_empty());
    }
}
