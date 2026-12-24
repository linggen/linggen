//! The five doors of a live talk, beside `/api/live/token`: `POST
//! /api/live/{open,call,rows,next,end}`. Every one of them asks [`who_may`]
//! first, every time: the owner, at this machine's own socket (a page's fetch
//! arrives there over the data channel), of a session that is theirs to
//! enter. What cannot be told is refused.
//!
//! A request names its session (so the seam judges it as any session named)
//! and, once open, its talk. What a page is told is a fixed word; its
//! sentences are its own.

use super::rows::Line;
use super::turn::{open, Asked};
use super::{ended_answer, find, told, Ended, Found, Refusal, Talk};
use crate::engine::live_loop::LiveCall;
use crate::server::chat::TurnedAway;
use crate::server::person::Person;
use crate::server::ServerState;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

/// How long a call is waited for before its page is told `working`: a voice
/// falls silent while it waits.
const CALL_WAIT: Duration = Duration::from_millis(1500);
/// How long a page stands at `next` before it is sent away empty.
const NEXT_WAIT: Duration = Duration::from_secs(20);
/// The longest id of a call: the service's own.
const MAX_CALL_ID: usize = 256;

#[derive(Deserialize)]
struct OpenRequest {
    session_id: String,
    /// The app the page is of.
    #[serde(default)]
    app: Option<String>,
    /// What goes on at the place now, in the page's words (a lesson).
    #[serde(default)]
    place_text: Option<String>,
    /// Lines of a talk that broke off, not known to be kept.
    #[serde(default)]
    rows: Vec<Line>,
    /// `realtime` or `cascade` (`mode`); none is realtime.
    #[serde(default)]
    mode: Option<String>,
    /// The page ends the talk when Ling calls `hang_up`; without it she is
    /// not given the tool.
    #[serde(default)]
    hangs_up: bool,
}

#[derive(Deserialize)]
struct CallRequest {
    session_id: String,
    talk: String,
    /// The service's id of the call.
    id: String,
    name: String,
    #[serde(default)]
    args: Value,
}

#[derive(Deserialize)]
struct RowsRequest {
    session_id: String,
    talk: String,
    rows: Vec<Line>,
}

#[derive(Deserialize)]
struct NextRequest {
    session_id: String,
    talk: String,
    /// The number of the last event the page has.
    #[serde(default)]
    after: u64,
    /// What the page's sockets used since it last said (`usage`).
    #[serde(default)]
    usage: Vec<super::usage::Used>,
}

#[derive(Deserialize)]
struct EndRequest {
    session_id: String,
    talk: String,
    /// What the page's sockets used since it last said (`usage`).
    #[serde(default)]
    usage: Vec<super::usage::Used>,
}

/// POST /api/live/open
pub(crate) async fn open_handler(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let asked = async {
        let req: OpenRequest = read(&body)?;
        let person = who_may(peer, &headers, &req.session_id)?;
        let asked = Asked {
            person,
            level: crate::server::api::pair::caller_level(&headers),
            session: req.session_id,
            app: req
                .app
                .map(|a| a.trim().to_string())
                .filter(|a| !a.is_empty()),
            place_text: req.place_text,
            lines: req.rows,
            mode: req.mode,
            hangs_up: req.hangs_up,
            at_this_mac: crate::server::api::ling_mem_connect::is_at_this_mac(peer, &headers),
        };
        open(&state, asked).await
    };
    answer(asked.await)
}

/// POST /api/live/call. `text_side` is answered here, never in the turn's
/// loop (`text_side`); every other call is the turn's.
pub(crate) async fn call_handler(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let asked = async {
        let req: CallRequest = read(&body)?;
        let talk = voice_of(talk_of((peer, &headers), &req.session_id, &req.talk)?)?;
        if req.id.is_empty() || req.id.len() > MAX_CALL_ID || req.name.trim().is_empty() {
            return Err(Refusal::BadRequest);
        }
        if req.name == crate::server::talk_view::TEXT_SIDE {
            return talk.text_side(&state, &req.id, &req.args).await;
        }
        talk.ask(LiveCall {
            id: req.id.clone(),
            tool: req.name,
            args: req.args,
            asked_anew: false,
        });
        Ok(talk.answer(&req.id, CALL_WAIT).await)
    };
    answer(asked.await)
}

/// POST /api/live/rows
pub(crate) async fn rows_handler(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let asked = async {
        let req: RowsRequest = read(&body)?;
        let talk = voice_of(talk_of((peer, &headers), &req.session_id, &req.talk)?)?;
        Ok(json!({"kept": talk.say(&state, &req.rows).await?}))
    };
    answer(asked.await)
}

/// POST /api/live/next
pub(crate) async fn next_handler(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let asked = async {
        let req: NextRequest = read(&body)?;
        match talk_of((peer, &headers), &req.session_id, &req.talk) {
            Ok(talk) => {
                super::usage::report(&talk, req.usage)?;
                Ok(talk.next(req.after, NEXT_WAIT).await)
            }
            Err(Refusal::Ended(why)) => Ok(told(Vec::new(), why)),
            Err(why) => Err(why),
        }
    };
    answer(asked.await)
}

/// POST /api/live/end
pub(crate) async fn end_handler(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let asked = async {
        let req: EndRequest = read(&body)?;
        let talk = talk_of((peer, &headers), &req.session_id, &req.talk)?;
        // Ended whatever its sums say: a page that sent bad ones is told so.
        talk.end(Ended::ByPage);
        super::usage::report(&talk, req.usage)?;
        Err(Refusal::Ended(talk.ended()))
    };
    answer(asked.await)
}

fn read<T: DeserializeOwned>(body: &[u8]) -> Result<T, Refusal> {
    serde_json::from_slice(body).map_err(|_| Refusal::BadRequest)
}

/// Who asks, when they may hold a live talk in `session`: the one judgment of
/// all five doors.
fn who_may(peer: SocketAddr, headers: &HeaderMap, session: &str) -> Result<Person, Refusal> {
    // A device's plain request over the network is never let this far.
    if !peer.ip().to_canonical().is_loopback() {
        return Err(Refusal::NotThisMac);
    }
    if let Some(refused) =
        crate::server::person::owners_only(crate::server::api::pair::caller_level(headers))
    {
        return Err(Refusal::NotOwner(refused));
    }
    let person = crate::server::person::of_headers(headers);
    let known = person.is_owner() && person.data_account().is_some();
    match known
        && !session.trim().is_empty()
        && crate::server::day_session::may_enter(session, &person)
    {
        true => Ok(person),
        false => Err(Refusal::NotTheirs),
    }
}

/// The talk a request names, for who may be in its session.
fn talk_of(
    (peer, headers): (SocketAddr, &HeaderMap),
    session: &str,
    talk: &str,
) -> Result<Arc<Talk>, Refusal> {
    who_may(peer, headers, session)?;
    match find(talk, session) {
        Found::Talk(talk) => Ok(talk),
        Found::Over(why) => Err(Refusal::Ended(Some(why))),
    }
}

/// A talk at a door of its voice (`call`, `rows`): a talk with no voice
/// has nothing there to serve.
fn voice_of(talk: Arc<Talk>) -> Result<Arc<Talk>, Refusal> {
    match talk.has_a_voice() {
        true => Ok(talk),
        false => Err(Refusal::ModeNotHere),
    }
}

fn answer(asked: Result<Value, Refusal>) -> Response {
    match asked {
        Ok(told) => Json(told).into_response(),
        Err(why) => why.into_response(),
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let (status, error) = match self {
            Self::NotOwner(refused) => return refused,
            Self::TurnedAway(TurnedAway::With { status, .. }) => (StatusCode::CONFLICT, status),
            Self::TurnedAway(away) => return away.into_response(),
            // No failure: the talk is over, and why.
            Self::Ended(why) => {
                return Json(ended_answer(why.unwrap_or(Ended::ByPage))).into_response()
            }
            Self::WrongSession(theirs) => {
                let body = json!({"error": "wrong_session", "session_id": theirs});
                return (StatusCode::CONFLICT, Json(body)).into_response();
            }
            Self::BadRequest => (StatusCode::BAD_REQUEST, "bad_request"),
            Self::PlaceTooLong => (StatusCode::BAD_REQUEST, "place_too_long"),
            Self::NotThisMac => (StatusCode::FORBIDDEN, "not_this_mac"),
            Self::NotTheirs => (StatusCode::FORBIDDEN, "not_theirs"),
            Self::ModeNotHere => (StatusCode::CONFLICT, "mode_not_here"),
            Self::NoSession => (StatusCode::NOT_FOUND, "no_session"),
            Self::NotHere => (StatusCode::CONFLICT, "not_here"),
            Self::Busy => (StatusCode::CONFLICT, "busy"),
            Self::Restarting => (StatusCode::SERVICE_UNAVAILABLE, "restarting"),
            Self::NotSaved => (StatusCode::INTERNAL_SERVER_ERROR, "not_saved"),
        };
        (status, Json(json!({"error": error}))).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::api::pair::{LEVEL_HEADER, TUNNEL_HEADER, TUNNEL_LOCAL};

    fn asks(ip: &str, headers: &[(&str, &str)], session: &str) -> Result<(), &'static str> {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            let name: axum::http::HeaderName = name.parse().unwrap();
            map.insert(name, value.parse().unwrap());
        }
        match who_may(SocketAddr::new(ip.parse().unwrap(), 5000), &map, session) {
            Ok(_) => Ok(()),
            Err(Refusal::NotThisMac) => Err("socket"),
            Err(Refusal::NotOwner(_)) => Err("level"),
            Err(_) => Err("person"),
        }
    }

    /// The owner at this machine's own socket, over the data channel or
    /// straight; nobody else, and nobody who cannot be told.
    #[test]
    fn only_the_owner_at_this_machines_socket_may() {
        let sid = "sess-not-kept-yet";
        let page = [(TUNNEL_HEADER, TUNNEL_LOCAL), (LEVEL_HEADER, "admin")];
        assert_eq!(asks("127.0.0.1", &[], sid), Ok(()));
        assert_eq!(asks("::ffff:127.0.0.1", &page, sid), Ok(()));
        assert_eq!(asks("192.168.1.9", &[], sid), Err("socket"));
        assert_eq!(asks("192.168.1.9", &page, sid), Err("socket"));
        assert_eq!(
            asks("127.0.0.1", &[(LEVEL_HEADER, "edit")], sid),
            Err("level")
        );
        assert_eq!(
            asks("127.0.0.1", &[(LEVEL_HEADER, "nonsense")], sid),
            Err("level")
        );
        // A level with no one it belongs to, a tunnel naming nobody.
        assert_eq!(
            asks("127.0.0.1", &[(LEVEL_HEADER, "admin")], sid),
            Err("person")
        );
        assert_eq!(
            asks(
                "127.0.0.1",
                &[(TUNNEL_HEADER, "1"), (LEVEL_HEADER, "admin")],
                sid
            ),
            Err("person")
        );
        assert_eq!(asks("127.0.0.1", &[], " "), Err("person"));
    }

    /// Every door asks the one judgment: five handlers, and no talk is found
    /// but through it.
    #[test]
    fn every_door_asks_who_may() {
        let code = include_str!("routes.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        assert_eq!(code.matches("_handler(").count(), 5);
        // The function, open's call, and the other four's through `talk_of`.
        assert_eq!(code.matches("who_may(peer").count(), 3);
        assert_eq!(code.matches("talk_of((peer, &headers)").count(), 4);
        assert_eq!(code.matches("find(talk, session)").count(), 1);
    }
}
