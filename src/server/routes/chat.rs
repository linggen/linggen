//! Sessions, chat turns, plans and questions (also reachable as named
//! WebRTC RPCs).

use super::Routes;
use crate::server::api::agents::{cancel_agent_run, remove_queued_message};
use crate::server::api::permissions::{
    get_session_permission, remove_session_permission, update_session_permission,
};
use crate::server::api::sessions::{
    create_session, default_model_api, delete_unified_session, get_session_image,
    get_skill_session_state, list_skill_sessions, remove_skill_session_api, rename_session_api,
    running_work_api,
};
use crate::server::chat::{
    approve_plan_handler, ask_user_response_handler, chat_handler, compact_chat_api,
    compact_config_api, edit_plan_handler, get_system_prompt_api, pending_ask_user_handler,
    reject_plan_handler,
};
use axum::routing::{delete, get, patch, post};

pub(super) fn routes() -> Routes {
    Routes::new()
        // Session management (create/rename/delete still via HTTP, data via page_state)
        .route("/api/sessions/all", delete(delete_unified_session))
        .route("/api/sessions", post(create_session))
        .route("/api/sessions", patch(rename_session_api))
        .route("/api/sessions/images", get(get_session_image))
        .route(
            "/api/sessions/continue",
            post(crate::server::old_claude::continue_api),
        )
        .route(
            "/api/sessions/day",
            get(crate::server::day_session::day_session_api),
        )
        .route("/api/notes", get(crate::server::api::notes::list_notes))
        .route(
            "/api/welcome/greet",
            post(crate::server::api::welcome::greet_api),
        )
        .route(
            "/api/welcome/act",
            post(crate::server::api::welcome::act_api),
        )
        .route("/api/sessions/running", get(running_work_api))
        .route("/api/sessions/default-model", get(default_model_api))
        .route(
            "/api/agent/wait",
            get(crate::server::mcp_agent::wait_socket),
        )
        .route(
            "/api/sessions/permission",
            get(get_session_permission)
                .patch(update_session_permission)
                .delete(remove_session_permission),
        )
        .route("/api/skill-sessions", get(list_skill_sessions))
        .route("/api/skill-sessions", delete(remove_skill_session_api))
        .route("/api/skill-sessions/state", get(get_skill_session_state))
        .route("/api/agent-cancel", post(cancel_agent_run))
        .route("/api/queue/remove", post(remove_queued_message))
        .route(
            "/api/queue/steer",
            post(crate::server::api::agents::steer_queued),
        )
        .route("/api/tasks/stop", post(crate::server::tasks::stop))
        .route("/api/tasks/end", post(crate::server::tasks::work_ended))
        .route("/api/engine/restart", post(crate::server::restart::restart))
        .route(
            "/api/restart/current",
            post(crate::server::restart::restart_current),
        )
        // Chat & plan
        .route("/api/chat", post(chat_handler))
        .route("/api/chat/clear", post(crate::server::chat::clear_chat_api))
        .route("/api/chat/compact", post(compact_chat_api))
        .route("/api/chat/compact_config", post(compact_config_api))
        .route("/api/chat/system-prompt", get(get_system_prompt_api))
        .route("/api/plan/approve", post(approve_plan_handler))
        .route("/api/plan/edit", post(edit_plan_handler))
        .route("/api/plan/reject", post(reject_plan_handler))
        .route("/api/ask-user-response", post(ask_user_response_handler))
        .route("/api/pending-ask-user", get(pending_ask_user_handler))
}
