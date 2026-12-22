//! The HTTP form of a verb: the body read as the verb's route always read
//! it, then [`Memory::call`](crate::Memory::call).
//!
//! A replica's write goes to the primary as its body came, before this
//! store parses it: a body this store cannot read is still the primary's to
//! judge, and is refused here (in axum's words, nothing queued) only when
//! the primary does not answer. `call::route` makes that decision for both.
//!
//! [`answer`] is the same for a caller whose args are JSON already (memory's
//! MCP server, the engine's door): the args fitted to the caller
//! (`Memory::fit`), the verb's route found by its path, its body checked as
//! the route's `Json` checks it, then the verb — every answer, refusals
//! included, as the route gives it, with no request made.
//!
//! Who a route's call is for: memory's routes are reached only by callers
//! the host has already admitted as this machine or a machine it approved
//! (the engine's `memory_host::routes`). This machine's call is its own use
//! ([`Who::Owner`]); a request the host marks as an approved machine's
//! ([`Forwarded`]) carries a body that machine's host fitted already, and
//! runs as given.

use super::state::SharedState;
use crate::call::kept::FULL_WAIT;
use crate::call::{route_of, Reply, Route, Who};
use crate::error::MemError;
use crate::ops::verbs;
use axum::body::{to_bytes, Body, Bytes};
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde_json::{json, Value};
use std::time::Duration;

/// A verb body's check, as its route's `Json` extractor makes it.
pub(crate) type Probe = fn(&[u8]) -> Result<(), JsonRejection>;

/// The [`Probe`] of a verb whose body is a `T`.
pub(crate) fn probe<T: DeserializeOwned>(bytes: &[u8]) -> Result<(), JsonRejection> {
    Json::<T>::from_bytes(bytes).map(drop)
}

/// `/api/memory/<verb>` as the router answers a JSON POST of `args` for
/// `who`: the caller's refusal, an empty 404 for a path the router has no
/// verb at, the body check's rejection, or the verb's answer.
pub async fn answer(state: SharedState, who: Who, verb: &str, args: Value) -> Response {
    answer_within(state, who, verb, args, FULL_WAIT).await
}

/// [`answer`] for a caller that stops waiting after `wait`: a write that
/// meets the model's warm-up is kept, and answered so, before then
/// (`call::kept`).
pub async fn answer_within(
    state: SharedState,
    who: Who,
    verb: &str,
    args: Value,
    wait: Duration,
) -> Response {
    // Refused first; the body is then checked as the caller sent it, as
    // its route checks it before anything else reads it. A verb that reads
    // no body is fitted from an empty one.
    let path = format!("/api/memory/{verb}");
    let args = match verbs::at_path(&path).is_some_and(|v| v.probe.is_none()) {
        true => object_or_empty(args),
        false => args,
    };
    let mut fit = args.clone();
    if let Err(refused) = state.fit(&who, verb, &mut fit) {
        return refused.into_response();
    }
    let Some(v) = verbs::at_path(&path) else {
        state.mark_request();
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(probe) = v.probe else {
        // A verb that reads no body is handed its fitted scope alone.
        return fitted(state, v.name, fit, wait).await;
    };
    match route_of(&state, v.name) {
        Route::Refuse => fitted(state, v.name, Value::Null, wait).await,
        Route::Here => match probe(&body_of(&args)) {
            Ok(()) => fitted(state, v.name, fit, wait).await,
            Err(rejection) => rejection.into_response(),
        },
        Route::Forward => forward_args(state, v, probe, &args, fit, wait).await,
    }
}

/// `args` when it is a JSON object, else `{}`.
fn object_or_empty(args: Value) -> Value {
    match args {
        Value::Object(_) => args,
        _ => Value::Object(Default::default()),
    }
}

/// The mark the host puts on a request from a machine it approved: its
/// body was fitted by that machine's own host (a replica's forwarded
/// write), so it runs as given ([`Who::Fitted`]). A request without it
/// is this machine's own use.
#[derive(Clone, Copy, Debug)]
pub struct Forwarded;

/// Whose a route's call is: the host's mark, else this machine's own use.
fn route_caller(req: &Request) -> Who {
    match req.extensions().get::<Forwarded>() {
        Some(Forwarded) => Who::Fitted,
        None => Who::Owner,
    }
}

/// The bytes a JSON POST of `args` carries.
fn body_of(args: &Value) -> Vec<u8> {
    serde_json::to_vec(args).unwrap_or_default()
}

/// [`forward`] for args that are JSON already: `sent` as the caller sent
/// them, `fit` as fitted to it.
async fn forward_args(
    state: SharedState,
    verb: &verbs::Verb,
    probe: Probe,
    sent: &Value,
    fit: Value,
    wait: Duration,
) -> Response {
    let rejection = match probe(&body_of(sent)) {
        Ok(()) => return fitted(state, verb.name, fit, wait).await,
        Err(rejection) => rejection,
    };
    match crate::replica::forward::forward_in_order(&state, verb.path, &fit).await {
        Some(answer) => answer.into_response(),
        None => rejection.into_response(),
    }
}

/// A route's call for `who`: fitted, then run.
async fn as_route(state: SharedState, who: Who, verb: &str, args: Value) -> Response {
    respond(state.call(&who, verb, args).await)
}

/// The verb run with args already fitted to their caller.
async fn fitted(state: SharedState, verb: &str, args: Value, wait: Duration) -> Response {
    respond(state.run(verb, args, wait).await)
}

/// The most a replica buffers of a write's body before it forwards it.
const MAX_BODY: usize = 16 * 1024 * 1024;

/// A verb that takes a JSON body of type `T`.
pub(crate) async fn serve<T: DeserializeOwned>(
    state: SharedState,
    verb: &str,
    req: Request,
) -> Response {
    let who = route_caller(&req);
    match route_of(&state, verb) {
        Route::Forward => forward::<T>(state, who, verb, req).await,
        // Refused before the body is read.
        Route::Refuse => as_route(state, who, verb, Value::Null).await,
        Route::Here => match args::<T>(req).await {
            Ok(args) => as_route(state, who, verb, args).await,
            Err(rejection) => rejection.into_response(),
        },
    }
}

/// A replica's write: buffered, then through `call` when this store can
/// read it; otherwise to the primary as sent — fitted to its caller first
/// (a body that is not JSON goes as `null`) — and refused here only if the
/// primary does not answer.
async fn forward<T: DeserializeOwned>(
    state: SharedState,
    who: Who,
    verb: &str,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_BODY).await else {
        return too_large();
    };
    let mut raw: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let rejection = match args::<T>(Request::from_parts(parts, Body::from(bytes))).await {
        Ok(args) => return as_route(state, who, verb, args).await,
        Err(rejection) => rejection,
    };
    if let Err(refused) = state.fit(&who, verb, &mut raw) {
        return refused.into_response();
    }
    let Some(path) = verbs::find(verb).map(|v| v.path) else {
        return rejection.into_response();
    };
    match crate::replica::forward::forward_in_order(&state, path, &raw).await {
        Some(answer) => answer.into_response(),
        None => rejection.into_response(),
    }
}

fn too_large() -> Response {
    let body = json!({ "ok": false, "error": "request body too large", "code": "REPLICA" });
    (StatusCode::BAD_REQUEST, Json(body)).into_response()
}

/// A verb that takes no arguments: its body is never read. Reached from
/// this machine only (an approved machine reaches no bare verb).
pub(crate) async fn bare(state: SharedState, verb: &str) -> Response {
    answer(state, Who::Owner, verb, Value::Null).await
}

fn respond(answer: Result<Reply, MemError>) -> Response {
    match answer {
        Ok(reply) => reply.into_response(),
        Err(e) => e.into_response(),
    }
}

/// The body as raw JSON — fields `T` does not name kept — refused exactly
/// as `Json<T>` refuses it: the content type first, then the size, then
/// the parse into `T`, in axum's own words.
pub(crate) async fn args<T: DeserializeOwned>(req: Request) -> Result<Value, JsonRejection> {
    let (parts, body) = req.into_parts();
    // `Json` checks the content type before it reads a byte; an empty body
    // asks it that alone.
    let probe = Request::from_parts(parts.clone(), Body::empty());
    if let Err(r @ JsonRejection::MissingJsonContentType(_)) =
        Json::<IgnoredAny>::from_request(probe, &()).await
    {
        return Err(r);
    }
    let bytes = Bytes::from_request(Request::from_parts(parts, body), &()).await?;
    Json::<T>::from_bytes(&bytes).map(drop)?;
    Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}
