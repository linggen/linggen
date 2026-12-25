//! Chat HTTP handler pipeline.
//!
//! Stages
//! ------
//! - [`handler`] — `chat_handler` entry point: the door (`stand`), the
//!   session's turn lock, then one of the three flows below. A new session's
//!   title is [`title`]'s, a message sent to a busy agent [`queue`]'s, the
//!   model a turn runs on [`member_model`]'s.
//! - [`skill_dispatch`] — slash-command (`/skill`) and trigger-prefix paths
//!   (incl. app-launcher branches and skill permission
//!   prompt).
//! - [`structured`] — the default agentic loop; promotes plan/PlanModeRequested
//!   outcomes back into the plan flow.
//! - [`plan_flow`] — plan-mode dispatch, plan execution, and
//!   approve/reject/edit handlers.
//! - [`admin`] — side-channel handlers (clear, compact, system-prompt
//!   export, AskUser response/pending) that don't run the
//!   agent loop.
//!
//! Cross-cutting helpers live in [`runtime`]: run_loop_with_tracking,
//! interrupt + AskUser bridge wiring, the thinking-channel forwarder,
//! and per-turn auto-recall.

mod admin;
mod clear_place;
pub(crate) use clear_place::clear_chat_api;
mod cloud_gate;
pub(crate) mod fold;
mod compact_rows;
#[cfg(test)]
mod entrance_lock;
pub(crate) mod hands;
mod handler;
pub(super) mod helpers;
mod light;
mod member_model;
pub(crate) mod members;
mod plan_flow;
pub(crate) mod policy;
pub(crate) mod presence;
pub(crate) mod queue;
mod restored_tools;
pub(crate) mod run_calls;
mod runtime;
#[cfg(test)]
mod session_cases_tests;
pub(crate) use runtime::recall_into_thread;
mod skill_dispatch;
mod structured;
pub(crate) mod thread;
mod title;
pub(crate) mod turn_place;
mod turn_start;
pub(crate) use turn_start::TurnStart;
pub(crate) mod types;

pub(crate) use admin::{
    ask_user_response_handler, compact_chat_api, compact_config_api,
    get_system_prompt_api, pending_ask_user_handler,
};
pub(crate) use handler::{
    client_id_of, person_is_here, stand, Stood, TurnOrigin, TurnedAway,
    chat_handler, new_chat, run_session_turn, ModelBy,
    say_in_session, start_turn, typed_spec,
};
pub(crate) use helpers::keep_status_row;
pub(crate) use light::{event_line, reply_in_session, reply_now, usable_models};
pub(crate) use plan_flow::{approve_plan_handler, edit_plan_handler, reject_plan_handler};
pub(crate) use queue::{mark_steered, question_open_for_queued, queued_session};
pub(crate) use restored_tools::{tool_row, ToolRow};
pub(crate) use runtime::{close_turn, close_voice_turn};
pub(super) use runtime::wire_engine_bridges;

use crate::engine::agent::AgentManager;
use crate::server::ServerState;
use std::path::PathBuf;
use std::sync::Arc;

/// Shared context passed to every per-turn dispatch flow (skill, trigger,
/// plan, structured, plan-execution). Built once in `chat_handler` and
/// in `approve_plan_handler` (for the resume-after-approval case).
pub(super) struct ChatRunCtx {
    pub(super) state: Arc<ServerState>,
    pub(super) manager: Arc<AgentManager>,
    pub(super) events_tx: crate::engine::event_bus::EventBus,
    pub(super) root: PathBuf,
    pub(super) agent_id: String,
    pub(super) session_id: Option<String>,
    pub(super) clean_msg: String,
    pub(super) images: Vec<String>,
    pub(super) policy: crate::engine::session_policy::SessionPolicy,
    /// Relayed-speaker agent id (e.g. "yinyue") — `None` when the user typed
    /// this themselves. One fact, two renderings: persisted as the message's
    /// from_id for the chat surfaces, prefixed as "[Yinyue]: …" for the model.
    pub(super) sender: Option<String>,
    /// Device this agent continues the user's task from (see `ChatRequest::via`).
    pub(super) via: Option<String>,
    /// Who started the turn: what it may read, whether a person spoke, and
    /// for a turn of hers whether her reply is held and which speaking
    /// contract the model reads (`turn_start`).
    pub(crate) start: TurnStart,
    /// The place this turn stands in: what it takes from an app
    /// (`turn_place`) is set from this when it starts and cleared when it
    /// ends.
    pub(crate) place: crate::engine::turn_place::TurnPlace,
    /// What this turn sets for itself (`AgentEngine::begin_turn`), put back
    /// when it ends.
    pub(crate) turn: crate::engine::turn_place::TurnSettings,
}

impl ChatRunCtx {
    /// The from_id this turn's incoming message persists under.
    pub(super) fn from_id(&self) -> &str {
        self.sender.as_deref().unwrap_or("user")
    }

    /// What the model reads for this turn: a relayed message carries its
    /// speaker inline, so the model knows who is asking.
    pub(super) fn labeled_msg(&self) -> String {
        let told = self.told();
        match (self.via.as_deref(), self.sender.as_deref()) {
            (Some(device), _) => via_line(device, &told),
            (None, Some(s)) => format!("[{}]: {told}", sender_label(s)),
            (None, None) => told,
        }
    }

    /// The message as the model is told it: with the speaking contract its
    /// origin names — the one place a turn of hers gets it, so a held turn
    /// without it cannot exist. The row the thread keeps stays `clean_msg`.
    pub(super) fn told(&self) -> String {
        match self.start.origin().contract() {
            Some(contract) => format!("{} {contract}", self.clean_msg),
            None => self.clean_msg.clone(),
        }
    }
}

/// A hand-off as the model reads it: the user's own request, which this
/// agent is now acting on — neither its past words nor another agent's.
pub(crate) fn via_line(device: &str, text: &str) -> String {
    let place = match device {
        "iphone" => "the phone",
        d => d,
    };
    format!("(Continuing your own task from {place} \u{2014} the user asked:) {text}")
}

/// "yinyue" → "Yinyue" — the display form of an agent id, shared by every
/// place that labels a cross-agent message.
pub(crate) fn sender_label(id: &str) -> String {
    let mut chars = id.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => id.to_string(),
    }
}

/// `content` with `from`'s label in front — "[Yinyue]: …" — unless it
/// carries exactly that label already (older relay rows baked it into the
/// text). Only the speaker's own label counts: a line that merely opens
/// with `[` ("[scene] …", a markdown link) is still labeled.
pub(crate) fn with_sender_label(from: &str, content: &str) -> String {
    let label = format!("[{}]:", sender_label(from));
    if content.starts_with(&label) {
        return content.to_string();
    }
    format!("{label} {content}")
}

/// Open a URL in the system's default browser. Used by skill app launchers
/// when the request originated from the local UI (no remote consumer).
pub(super) fn open_in_browser(url: &str) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(url).spawn()?;
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open").arg(url).spawn()?;
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", url])
            .spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod via_tests {
    use super::via_line;

    #[test]
    fn a_hand_off_is_the_users_request_not_another_agent() {
        let l = via_line("iphone", "how many songs?");
        assert!(l.starts_with("(Continuing your own task from the phone"));
        assert!(l.ends_with("how many songs?"));
        assert!(!l.starts_with('['));
    }
}
