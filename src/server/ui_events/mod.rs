//! ServerEvent → UiEvent: the one shape every surface reads off the wire.
//!
//! The dispatch below only routes a variant to its family; each family
//! module builds its events with [`Ui`] so every event carries the same
//! seq/rev/ts header without repeating it.

mod activity;
mod audience;
mod chat;
mod data;
mod global;
mod pet;
mod place;

pub(crate) use audience::{audience, Audience};
pub(crate) use place::{pending_ask, with_place};

/// Offers under her labels as a page draws them: one button each, in the
/// same shape on her bubble's cue (`pet_speak`), her live row (`message`) and
/// a saved row's meta (`api::page_rows`).
pub(crate) fn offer_buttons(shown: Vec<crate::perception::offer::Shown>) -> serde_json::Value {
    let buttons: Vec<data::OfferButton> = shown.into_iter().map(Into::into).collect();
    serde_json::to_value(buttons).unwrap_or_default()
}

use crate::engine::events::{ServerEvent, UiEvent, GLOBAL};

pub(crate) const UI_KIND_MESSAGE: &str = "message";
pub(crate) const UI_KIND_ACTIVITY: &str = "activity";
pub(crate) const UI_KIND_QUEUE: &str = "queue";
pub(crate) const UI_KIND_TASKS: &str = "tasks";
pub(crate) const UI_KIND_RUN: &str = "run";
pub(crate) const UI_KIND_TOKEN: &str = "token";
pub(crate) const UI_KIND_TEXT_SEGMENT: &str = "text_segment";
pub(crate) const UI_KIND_CONTENT_BLOCK: &str = "content_block";
pub(crate) const UI_KIND_TURN_COMPLETE: &str = "turn_complete";
pub(crate) const UI_KIND_DEVICE_TOPIC: &str = "device_topic";
pub(crate) const UI_KIND_SKILL_SAVE_CHANGED: &str = "skill_save_changed";
pub(crate) const UI_KIND_QUESTS_CHANGED: &str = "quests_changed";
pub(crate) const UI_KIND_LEAVE_ALONE_CHANGED: &str = "leave_alone_changed";
pub(crate) const UI_KIND_ALLOWANCE_SPENT: &str = "allowance_spent";

pub(crate) const UI_PHASE_SYNC: &str = "sync";
pub(crate) const UI_PHASE_OUTCOME: &str = "outcome";
pub(crate) const UI_PHASE_CONTEXT_USAGE: &str = "context_usage";
pub(crate) const UI_PHASE_SUBAGENT_SPAWNED: &str = "subagent_spawned";
pub(crate) const UI_PHASE_SUBAGENT_RESULT: &str = "subagent_result";
pub(crate) const UI_PHASE_PLAN_UPDATE: &str = "plan_update";
pub(crate) const UI_PHASE_DOING: &str = "doing";
pub(crate) const UI_PHASE_DONE: &str = "done";
pub(crate) const UI_PHASE_RESYNC: &str = "resync";

/// The header every event of one mapping shares.
#[derive(Clone, Copy)]
struct Ui {
    seq: u64,
    ts_ms: u64,
}

impl Ui {
    fn event(self, id: String, kind: &str) -> UiEvent {
        UiEvent {
            id,
            seq: self.seq,
            rev: self.seq,
            ts_ms: self.ts_ms,
            kind: kind.to_string(),
            phase: None,
            text: None,
            agent_id: None,
            session_id: None,
            project_root: None,
            run_id: None,
            data: None,
            place: None,
        }
    }
}

pub(crate) fn map_server_event_to_ui_message(
    event: ServerEvent,
    seq: u64,
    receiver: &crate::server::person::Person,
) -> Option<UiEvent> {
    let ui = map_event(event, seq, crate::server::rooms_switch::on(), receiver)?;
    // A turn the engine started for her shows nothing on a page: decided
    // in one place (`resident::shows_on_page`).
    let shown = crate::server::resident::shows_on_page(
        &ui.kind,
        ui.agent_id.as_deref(),
        ui.session_id.as_deref(),
        ui.run_id.as_deref(),
    );
    shown.then_some(ui)
}

/// [`map_server_event_to_ui_message`], with the rooms switch given: room chat
/// reaches no page while rooms are off, whichever way it was sent.
fn map_event(
    event: ServerEvent,
    seq: u64,
    rooms_on: bool,
    receiver: &crate::server::person::Person,
) -> Option<UiEvent> {
    use ServerEvent::*;
    let ui = Ui {
        seq,
        ts_ms: crate::util::now_ts_ms(),
    };
    match &event {
        RoomChat { .. } if !rooms_on => None,
        PetVoice { .. } | PetSpeak { .. } | PetExpress { .. } => pet::map(event, ui),
        Message { .. }
        | Token { .. }
        | TextSegment { .. }
        | ContentBlockStart { .. }
        | ContentBlockUpdate { .. }
        | TurnComplete { .. }
        | AskUser { .. }
        | WidgetResolved { .. }
        | NoticeTold { .. }
        | Followups { .. }
        | ModelFallback { .. }
        | ToolProgress { .. } => chat::map(event, ui),
        AgentStatus { .. }
        | QueueUpdated { .. }
        | TasksUpdated { .. }
        | StateUpdated
        | Outcome { .. }
        | ContextUsage { .. }
        | SubagentSpawned { .. }
        | SubagentResult { .. }
        | PlanUpdate { .. }
        | Resync { .. } => activity::map(event, ui),
        SessionCreated { .. }
        | Notification(_)
        | AppLaunched { .. }
        | WorkingFolderChanged { .. }
        | RoomChat { .. }
        | SkillSaveChanged { .. }
        | QuestsChanged { .. }
        | LeaveAloneChanged { .. }
        | AllowanceSpent { .. }
        | DeviceTopic { .. } => global::map(event, ui, receiver),
        // Internal: consumed by Yinyue's watch loop, never a UI banner.
        AgentChat { .. } => None,
        // Internal: the server folds it into `tasks` (server/tasks.rs).
        BackgroundTask { .. } => None,
        // Per-peer — handled directly in forward.rs (the present flag depends on
        // the receiving peer's id), so it never goes through this shared mapping.
        YinyuePresenterChanged => None,
        // MissionTriggered is a lifecycle signal, not a chat activity.
        // SessionCreated + AgentStatus(Working) already convey the visible start
        // to the UI; routing this as activity caused a stray "Mission triggered"
        // line inside the session transcript.
        MissionTriggered { .. } => None,
        // RoomDisabled is handled directly in peer.rs — no UI event needed.
        RoomDisabled => None,
    }
}

#[cfg(test)]
mod tests;
