//! A conversation's own events: messages, streamed tokens, content blocks,
//! questions and hints — everything drawn inside one session's chat.

use super::data::{
    AskUserData, ContentBlockStartData, ContentBlockUpdateData, FollowupsData, MessageData,
    ModelFallbackData, TextSegmentData, TokenData, ToolProgressData, TurnCompleteData,
    NoticeToldData, WidgetResolvedData,
};
use super::{
    Ui, UI_KIND_CONTENT_BLOCK, UI_KIND_MESSAGE, UI_KIND_TEXT_SEGMENT, UI_KIND_TOKEN,
    UI_KIND_TURN_COMPLETE, UI_PHASE_DONE,
};
use crate::engine::events::{ServerEvent, UiEvent};

pub(super) fn map(event: ServerEvent, ui: Ui) -> Option<UiEvent> {
    let seq = ui.seq;
    match event {
        ServerEvent::SessionReset { session_id } => Some(
            ui.event(format!("reset-{seq}"), "session_reset")
                .global()
                .data(serde_json::json!({"session_id":session_id})),
        ),
        ServerEvent::Message {
            from,
            to,
            content,
            session_id,
            run_id,
            parent_agent_id,
            client_id,
            via,
            via_note,
            images,
            offers,
        } => {
            let cleaned = crate::engine::tool_render::sanitize_message_for_ui(&from, &content)?;
            let silent = crate::server::resident::is_silent_reply(&from, &content);
            Some(
                ui.event(format!("msg-{seq}"), UI_KIND_MESSAGE)
                    .text(cleaned)
                    .agent(from.clone())
                    .session(session_id)
                    .run(run_id.clone())
                    .data(MessageData {
                        role: if crate::state_fs::RowAuthor::of(&from).is_person() { "user" } else { "assistant" }.to_string(),
                        from,
                        to,
                        // Subagent routing keys — present only when emitted
                        // from a delegated engine. handleMessage in the UI
                        // uses these to route the bubble into SubagentPane
                        // instead of the parent's main chat (the gap that
                        // was leaking "ENCODED encoded=0" into chat). A
                        // top-level message's run rides `UiEvent::run_id`
                        // only: the phone app reads a set `data.run_id` as a
                        // subagent's and drops the message.
                        run_id: parent_agent_id.as_ref().and(run_id.clone()),
                        parent_agent_id,
                        client_id,
                        via,
                        via_note,
                        silent,
                        images,
                        offers: offers.into_iter().map(Into::into).collect(),
                    }),
            )
        }
        ServerEvent::Token {
            agent_id,
            token,
            done,
            thinking,
            session_id,
            run_id,
        } => {
            let mut e = ui
                .event(format!("token-{agent_id}-{seq}"), UI_KIND_TOKEN)
                .text(token)
                .agent(agent_id)
                .session(session_id)
                .run(run_id);
            if done {
                e = e.phase(UI_PHASE_DONE);
            }
            if thinking {
                e = e.data(TokenData { thinking: true });
            }
            Some(e)
        }
        ServerEvent::TextSegment {
            agent_id,
            text,
            parent_id,
            session_id,
            run_id,
        } => Some(
            ui.event(format!("text-seg-{agent_id}-{seq}"), UI_KIND_TEXT_SEGMENT)
                .text(text)
                .agent(agent_id)
                .session(session_id)
                .run(run_id)
                .data(TextSegmentData { parent_id }),
        ),
        ServerEvent::ContentBlockStart {
            agent_id,
            block_id,
            block_type,
            tool,
            args,
            parent_id,
            session_id,
            run_id,
            parent_run_id,
        } => Some(
            ui.event(format!("cb-start-{block_id}"), UI_KIND_CONTENT_BLOCK)
                .phase("start")
                .agent(agent_id)
                .session(session_id)
                .run(run_id.clone())
                .data(ContentBlockStartData {
                    block_id,
                    block_type,
                    tool,
                    args,
                    parent_id,
                    run_id,
                    parent_run_id,
                }),
        ),
        ServerEvent::ContentBlockUpdate {
            agent_id,
            block_id,
            status,
            summary,
            is_error,
            parent_id,
            extra,
            session_id,
            run_id,
            parent_run_id,
        } => {
            // Extra fields ride flat beside the fixed ones so the frontend
            // receives them in one object.
            let data = ContentBlockUpdateData {
                block_id: block_id.clone(),
                status,
                summary: summary.clone(),
                is_error,
                parent_id,
                run_id: run_id.clone(),
                parent_run_id,
                extra: match extra {
                    Some(serde_json::Value::Object(map)) => map,
                    _ => serde_json::Map::new(),
                },
            };
            let mut e = ui
                .event(format!("cb-update-{block_id}-{seq}"), UI_KIND_CONTENT_BLOCK)
                .phase("update")
                .agent(agent_id)
                .session(session_id)
                .run(run_id)
                .data(data);
            e.text = summary;
            Some(e)
        }
        ServerEvent::TurnComplete {
            agent_id,
            duration_ms,
            context_tokens,
            parent_id,
            session_id,
            run_id,
            parent_run_id,
        } => Some(
            ui.event(
                format!("turn-complete-{agent_id}-{seq}"),
                UI_KIND_TURN_COMPLETE,
            )
            .agent(agent_id)
            .session(session_id)
            .run(run_id.clone())
            .data(TurnCompleteData {
                duration_ms,
                context_tokens,
                parent_id,
                run_id,
                parent_run_id,
            }),
        ),
        ServerEvent::AskUser {
            agent_id,
            question_id,
            questions,
            session_id,
        } => Some(
            ui.event(format!("ask-user-{question_id}"), "ask_user")
                .agent(agent_id)
                .session(session_id)
                .data(AskUserData {
                    question_id,
                    questions,
                }),
        ),
        ServerEvent::WidgetResolved {
            widget_id,
            session_id,
        } => Some(
            ui.event(format!("resolved-{widget_id}"), "widget_resolved")
                .session(session_id)
                .data(WidgetResolvedData { widget_id }),
        ),
        ServerEvent::NoticeTold {
            session_id,
            run_id,
            question_id,
            at,
            line,
        } => Some(
            ui.event(format!("notice-told-{seq}"), "notice_told")
                .session(session_id)
                .data(NoticeToldData { run_id, question_id, at, line }),
        ),
        ServerEvent::Followups {
            agent_id,
            items,
            run_id,
            session_id,
        } => Some(
            ui.event(format!("followups-{agent_id}-{seq}"), "followups")
                .agent(agent_id)
                .session(session_id)
                .run(run_id.clone())
                .data(FollowupsData { items, run_id }),
        ),
        ServerEvent::ModelFallback {
            agent_id,
            preferred_model,
            actual_model,
            preferred_name,
            actual_name,
            reason,
            run_id,
            subagent,
            session_id,
        } => Some(
            ui.event(format!("model-fallback-{agent_id}-{seq}"), "model_fallback")
                .text(reason.sentence(&preferred_name, &actual_name))
                .agent(agent_id)
                .session(session_id)
                .data(ModelFallbackData {
                    preferred_model,
                    actual_model,
                    preferred_name,
                    actual_name,
                    reason,
                    run_id,
                    subagent,
                }),
        ),
        ServerEvent::ToolProgress {
            agent_id,
            tool,
            line,
            stream,
            session_id,
            run_id,
        } => Some(
            ui.event(format!("tool-progress-{agent_id}-{seq}"), "tool_progress")
                .text(line.clone())
                .agent(agent_id)
                .session(session_id)
                .run(run_id)
                .data(ToolProgressData { tool, line, stream }),
        ),
        _ => None,
    }
}
