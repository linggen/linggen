//! `POST /api/memory/dream_lease` — retired (`ops::lease`): an older
//! runbook's acquire / renew / release is answered ok and does nothing. A
//! replica still refuses it, as it refuses every dream call
//! (`replica::forward`).

use axum::{
    extract::{Request, State},
    response::Response,
    routing::post,
    Router,
};

use crate::http::state::SharedState;
use crate::http::verb;
use crate::ops::lease::RetiredLeaseRequest;

pub fn router() -> Router<SharedState> {
    Router::new().route("/api/memory/dream_lease", post(dream_lease))
}

async fn dream_lease(State(state): State<SharedState>, req: Request) -> Response {
    verb::serve::<RetiredLeaseRequest>(state, "dream_lease", req).await
}
