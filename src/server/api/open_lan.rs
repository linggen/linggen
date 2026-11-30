//! The open-network switch, as Settings sets it (`server::open_lan` decides
//! what it does):
//!
//!   GET /api/open-lan    `{on, at_this_mac, warning}` — the switch, whether the asker may move it, the sentence to show while it is on
//!   PUT /api/open-lan    `{"on": bool}` — set only at this Mac
//!
//! Admin class. Moving the switch is for someone at this machine
//! (`ling_mem_connect::is_at_this_mac`) — which includes whoever the switch
//! itself let in — never a paired device or another machine. `ling open-lan`
//! calls the PUT while the engine runs, so the engine is the one writer.

use axum::{
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};
use std::sync::Arc;

use crate::server::ServerState;

pub(crate) async fn get(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> Response {
    Json(json!({
        "on": state.manager.open_lan(),
        "at_this_mac": crate::server::api::ling_mem_connect::is_at_this_mac(peer, &headers),
        "warning": crate::server::open_lan::WARNING,
    }))
    .into_response()
}

pub(crate) async fn set(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let err = |code: StatusCode, msg: &str| (code, Json(json!({ "error": msg }))).into_response();
    if !crate::server::api::ling_mem_connect::is_at_this_mac(peer, &headers) {
        return err(StatusCode::FORBIDDEN, "only at this Mac");
    }
    let Some(on) = body.get("on").and_then(Value::as_bool) else {
        return err(StatusCode::BAD_REQUEST, "on is true or false");
    };
    if let Err(e) = state.manager.set_open_lan(on).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &format!("persist: {e}"));
    }
    tracing::info!("[gate] open network {}", if on { "on" } else { "off" });
    Json(json!({ "on": on })).into_response()
}
