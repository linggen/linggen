//! `POST /api/welcome/greet` — this Mac's page rings for Ling's greeting
//! when its welcome says she can answer; whether it is due is
//! `server::welcome`'s alone, so a second ring starts nothing.

use std::sync::Arc;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;

use crate::server::ServerState;

#[derive(Deserialize, Default)]
pub(crate) struct GreetRequest {
    /// The chat the page shows, where the card stood; none on a fresh Mac.
    #[serde(default)]
    session_id: Option<String>,
}

pub(crate) async fn greet_api(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Json(req): Json<GreetRequest>,
) -> Json<serde_json::Value> {
    let asker = crate::server::person::of_headers(&headers);
    match crate::server::welcome::greet(&state, &asker, req.session_id.as_deref()).await {
        Ok(()) => Json(serde_json::json!({ "started": true })),
        Err(why) => Json(serde_json::json!({ "started": false, "why": format!("{why:?}") })),
    }
}

#[derive(Deserialize)]
pub(crate) struct ActRequest {
    /// Round two's enrollment key, as the page was given it in the view.
    key: String,
    #[serde(flatten)]
    action: crate::server::welcome::Action,
}

/// `POST /api/welcome/act` — the page's welcome control: a name, a survey
/// choice or skip, today's tip, or stop tips. The owner's own page only;
/// whether the action is due and what it does are `server::welcome`'s alone.
pub(crate) async fn act_api(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Json(req): Json<ActRequest>,
) -> axum::response::Response {
    let asker = crate::server::person::of_headers(&headers);
    if !asker.is_owner() {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    match crate::server::welcome::act(&state, &req.key, req.action).await {
        Some(()) => Json(serde_json::json!({ "done": true })).into_response(),
        None => axum::http::StatusCode::CONFLICT.into_response(),
    }
}
