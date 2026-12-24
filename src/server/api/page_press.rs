//! An app's open page on this Mac, standing for Ling's presses
//! (`engine::page_press`, `shared/page-press.js`):
//!
//!   POST /api/apps/{skill}/presses         {page, front} → {press: {id, button, args} | null}
//!   POST /api/apps/{skill}/presses/answer  {id, done, said} → {heard}
//!
//! The first is a long poll: a page stands at it for as long as it is open.
//! Only this Mac's own page stands here: a page opened elsewhere, a phone and
//! another account's device are refused, so Ling never presses what the
//! person at this Mac does not see.

use crate::engine::page_press::{self, Said, Seat};
use crate::server::ServerState;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

/// How long a page stands before it is sent away empty.
const STAND_WAIT: Duration = Duration::from_secs(20);

#[derive(Deserialize)]
pub(crate) struct StandBody {
    /// The page's own name for itself: standing again under it takes its
    /// earlier place.
    page: String,
    /// The person sees this page.
    #[serde(default)]
    front: bool,
}

#[derive(Deserialize)]
pub(crate) struct AnswerBody {
    id: String,
    done: bool,
    said: String,
}

pub(crate) async fn stand(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(skill): Path<String>,
    headers: HeaderMap,
    Json(body): Json<StandBody>,
) -> Response {
    if !(1..=64).contains(&body.page.len()) {
        return refuse(StatusCode::BAD_REQUEST, "bad_page");
    }
    if state.skills.get_skill(&skill).await.is_none() {
        return refuse(StatusCode::NOT_FOUND, "no_skill");
    }
    match seat_of(peer, &headers, skill) {
        Ok(seat) => {
            let press = page_press::stand(&seat, &body.page, body.front, STAND_WAIT).await;
            Json(json!({ "press": press })).into_response()
        }
        Err(refused) => refused,
    }
}

pub(crate) async fn answer(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(skill): Path<String>,
    headers: HeaderMap,
    Json(body): Json<AnswerBody>,
) -> Response {
    match seat_of(peer, &headers, skill) {
        Ok(seat) => {
            let said = Said {
                done: body.done,
                said: body.said,
            };
            Json(json!({ "heard": page_press::answer(&seat, &body.id, said) })).into_response()
        }
        Err(refused) => refused,
    }
}

/// The seat the asking page has: `app`'s, in the data of the account this
/// Mac is signed in to, for this Mac's own page alone.
fn seat_of(peer: SocketAddr, headers: &HeaderMap, app: String) -> Result<Seat, Response> {
    if !super::ling_mem_connect::is_at_this_mac(peer, headers) {
        return Err(refuse(StatusCode::FORBIDDEN, "not_this_mac"));
    }
    if let Some(refused) = crate::server::person::owners_only(super::pair::caller_level(headers)) {
        return Err(refused);
    }
    let person = crate::server::person::of_headers(headers);
    crate::server::person::app_reach(&person, &app)?;
    match person.data_account() {
        Some(account) => Ok(Seat { app, account }),
        None => Err(refuse(StatusCode::FORBIDDEN, "not_theirs")),
    }
}

fn refuse(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "error": error }))).into_response()
}
