//! The user's other surfaces: pairing, WebRTC signaling, topics, skill
//! sync, the browser bridge, MCP, and the companion's voice and events.

use super::Routes;
use crate::server::{anthropic_gateway, api, bridge, live_talk, mcp, rtc};
use axum::routing::{get, patch, post, put};

pub(super) fn routes() -> Routes {
    Routes::new()
        // Companion
        .route("/api/tts", post(api::tts::tts_handler).get(api::tts::tts_status_handler))
        // A minute of audio is over the framework's body limit once it is JSON.
        .route(
            "/api/stt",
            post(api::stt::stt_handler)
                .layer(axum::extract::DefaultBodyLimit::max(api::stt::BODY_LIMIT))
                .get(api::stt::stt_status_handler),
        )
        // Live voice: a one-session token for an app's page (owner only)
        .route("/api/live", get(api::live::status_handler))
        .route("/api/live/token", post(api::live::token_handler))
        // A live talk as a turn of its session (owner only, this machine's own socket)
        .route("/api/live/open", post(live_talk::routes::open_handler))
        .route("/api/live/call", post(live_talk::routes::call_handler))
        .route("/api/live/rows", post(live_talk::routes::rows_handler))
        .route("/api/live/next", post(live_talk::routes::next_handler))
        .route("/api/live/end", post(live_talk::routes::end_handler))
        .route("/api/yinyue/chat", post(api::yinyue::chat_handler))
        .route("/api/yinyue/event", post(api::yinyue::event_handler))
        .route("/api/yinyue/answer", post(api::yinyue::answer_handler))
        .route("/api/presence", post(api::yinyue::presence_handler))
        // Browser bridge and the MCP front door
        .route("/api/bridge/socket", get(bridge::socket_handler))
        .route("/api/bridge/call", post(bridge::call_handler))
        .route("/api/bridge/status", get(bridge::status_handler))
        .route("/mcp", post(mcp::post_handler).get(mcp::get_handler))
        // Anthropic Messages API over the user's models (`ling claude`)
        .route(
            "/anthropic/v1/messages",
            post(anthropic_gateway::messages_handler),
        )
        .route(
            "/anthropic/v1/messages/count_tokens",
            post(anthropic_gateway::count_tokens_handler),
        )
        .route(
            "/anthropic/v1/models",
            get(anthropic_gateway::models_handler),
        )
        // WebRTC signaling
        .route("/api/rtc/whip", post(rtc::whip_handler))
        .route("/api/rtc/token", get(rtc::whip_token_handler))
        // Pairing
        .route("/api/pair/request", post(api::pair::post_pair_request))
        .route("/api/pair/confirm", post(api::pair::post_pair_confirm))
        .route(
            "/api/pair/qr-confirm",
            post(api::pair::post_pair_qr_confirm),
        )
        .route(
            "/api/pair/window/keepalive",
            post(api::pair::post_pair_window_keepalive),
        )
        .route("/api/pair/info", get(api::pair::get_pair_info))
        .route("/api/pair/me", get(api::pair::get_pair_me))
        .route("/api/pair/qr", get(api::pair::get_pair_qr))
        .route(
            "/api/pair/local-network/settings",
            post(api::pair::open_local_network_settings),
        )
        .route(
            "/api/pair/devices/{id}",
            patch(api::pair::rename_pair_device).delete(api::pair::delete_pair_device),
        )
        // The household: each person's settings, set at this Mac only
        .route("/api/people", get(api::people::list))
        .route("/api/people/owner", put(api::people::set_owner_side))
        .route("/api/people/{person}", put(api::people::set_person))
        .route("/pair", get(api::pair::get_pair_page))
        // A LAN machine asking ling-mem to share memory: Allow / Deny here
        .route(
            "/api/ling-mem/connect/pending",
            get(api::ling_mem_connect::pending),
        )
        .route(
            "/api/ling-mem/connect/{id}/{verdict}",
            post(api::ling_mem_connect::decide),
        )
        // Memory's own two settings (keep days, recall threshold) — owner only
        .route(
            "/api/ling-mem/config",
            get(api::ling_mem_config::get_config).put(api::ling_mem_config::put_config),
        )
        // Primary or replica — the local ling-mem's own setting
        .route(
            "/api/ling-mem/primary",
            get(api::ling_mem_primary::get_primary).put(api::ling_mem_primary::put_primary),
        )
        // Push: the phone registers and acks; the Mac raises (doc/phone-push-spec.md)
        .route(
            "/api/push/device",
            post(crate::server::push::post_device).delete(crate::server::push::delete_device),
        )
        .route("/api/push/told", post(crate::server::push::post_told))
        .route("/api/push/status", get(crate::server::push::get_status))
        .route("/api/push/notice", post(crate::server::push::post_notice))
        // Topics and the activity log
        .route("/api/topic/publish", post(api::topic::publish))
        .route("/api/topic/latest", get(api::topic::latest))
        .route(
            "/api/activity",
            post(api::activity::record).get(api::activity::recent),
        )
        // Skill-declared sync
        .route(
            "/api/skill-sync/{skill}/items",
            get(api::skill_sync::get_items),
        )
        .route(
            "/api/skill-sync/{skill}/file",
            get(api::skill_sync::get_file),
        )
        .route(
            "/api/skill-sync/{skill}/devices",
            get(api::skill_sync::get_devices),
        )
        .route(
            "/api/skill-sync/{skill}/have",
            post(api::skill_sync::post_have),
        )
        // What the owner shares of an app's sync folder
        .route(
            "/api/skill-share/{skill}",
            get(api::skill_sync::share::get).put(api::skill_sync::share::set),
        )
        .route("/api/skill-share/{skill}/items", get(api::skill_sync::share::items))
        .route("/api/skill-share/{skill}/file", get(api::skill_sync::share::file))
}
