//! Who is told of an event: the one decision, taken on the event itself so
//! that a new kind does not compile until it says who hears it. The channel
//! (`rtc::peer::forward`) judges each device by it.

use crate::engine::events::ServerEvent;

/// Who an event is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Audience<'a> {
    /// This Mac's owner.
    Owner,
    /// Those who may be sent this session (`day_session::may_be_sent`); one
    /// that names none is the owner's.
    Session(Option<&'a str>),
    /// Yinyue's voice and expression: the one surface that holds her, of the
    /// person whose session she said it in (`None`: her own thread).
    HerHolder(Option<&'a str>),
    /// Every surface. What it may read of it, its mapping decides (a device
    /// topic and a quests change are made for their receiver).
    Everyone,
    /// No page: the engine's own signal, or one the channel answers itself.
    NoPage,
}

pub(crate) fn audience(event: &ServerEvent) -> Audience<'_> {
    use ServerEvent::*;
    match event {
        PetSpeak { session_id, .. } | PetExpress { session_id, .. } => {
            Audience::HerHolder(session_id.as_deref())
        }
        // Quests, a list left alone: the mapping makes them for the account whose they are, and
        // for no other (`ui_events::global`).
        PetVoice { .. } | RoomChat { .. } | DeviceTopic { .. } | QuestsChanged { .. } | LeaveAloneChanged { .. } => {
            Audience::Everyone
        }
        Notification(_) | SkillSaveChanged { .. } => Audience::Owner,
        SessionCreated { session_id, .. }
        | QueueUpdated { session_id, .. }
        | TasksUpdated { session_id, .. }
        | WorkingFolderChanged { session_id, .. } => Audience::Session(Some(session_id)),
        Message { session_id, .. }
        | NoticeTold { session_id, .. }
        | SubagentSpawned { session_id, .. }
        | SubagentResult { session_id, .. }
        | AgentStatus { session_id, .. }
        | ContextUsage { session_id, .. }
        | Outcome { session_id, .. }
        | Token { session_id, .. }
        | PlanUpdate { session_id, .. }
        | TextSegment { session_id, .. }
        | AskUser { session_id, .. }
        | WidgetResolved { session_id, .. }
        | Followups { session_id, .. }
        | ModelFallback { session_id, .. }
        | ToolProgress { session_id, .. }
        | AppLaunched { session_id, .. }
        | ContentBlockStart { session_id, .. }
        | ContentBlockUpdate { session_id, .. }
        | TurnComplete { session_id, .. }
        | AllowanceSpent { session_id, .. } => Audience::Session(session_id.as_deref()),
        StateUpdated
        | YinyuePresenterChanged
        | Resync { .. }
        | AgentChat { .. }
        | BackgroundTask { .. }
        | MissionTriggered { .. }
        | RoomDisabled => Audience::NoPage,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Her voice goes to the surface that holds her, her mute to every one;
    /// a session's event to its people, a new session's among them; what
    /// names no session of its own to the owner.
    #[test]
    fn each_event_says_who_hears_it() {
        let express = ServerEvent::PetExpress {
            emotion: None,
            action: None,
            session_id: Some("s".into()),
        };
        assert_eq!(audience(&express), Audience::HerHolder(Some("s")));
        assert_eq!(
            audience(&ServerEvent::PetVoice { muted: true }),
            Audience::Everyone
        );
        let made = ServerEvent::SessionCreated {
            session_id: "s".into(),
            title: "T".into(),
            creator: "user".into(),
            project: None,
            project_name: None,
            skill: None,
            mission_id: None,
        };
        assert_eq!(audience(&made), Audience::Session(Some("s")));
        let nowhere = ServerEvent::WidgetResolved {
            widget_id: "w".into(),
            session_id: None,
        };
        assert_eq!(audience(&nowhere), Audience::Session(None));
        let saved = ServerEvent::SkillSaveChanged {
            skill: "dice".into(),
            version: 1,
            conflicts: Default::default(),
        };
        assert_eq!(audience(&saved), Audience::Owner);
        let quests = ServerEvent::QuestsChanged {
            app: "health".into(),
            place: "/kept".into(),
        };
        assert_eq!(audience(&quests), Audience::Everyone);
        let left = ServerEvent::LeaveAloneChanged {
            account: crate::account::data::DataAccount::Local,
        };
        assert_eq!(audience(&left), Audience::Everyone);
    }
}
