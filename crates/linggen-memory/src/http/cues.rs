//! `POST /api/memory/cues` — what facts about the person are for
//! (`ops::cues`).

use super::state::SharedState;
use super::verb;
use crate::ops::cues::CuesRequest;
use axum::extract::{Request, State};
use axum::response::Response;
use axum::Router;

pub fn router() -> Router<SharedState> {
    use axum::routing::post;
    Router::new().route("/api/memory/cues", post(cues))
}

async fn cues(State(state): State<SharedState>, req: Request) -> Response {
    verb::serve::<CuesRequest>(state, "cues", req).await
}
