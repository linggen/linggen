//! Which MCP revision a request at the door speaks, and everything that
//! differs by it. The one place: the rest of the door asks [`Revision`]'s
//! methods here and names no version itself. The versions and the message
//! keys are `linggen_engine::mcp_revision`, shared with Linggen's own client.
//!
//! - **`Handshake`** (2025-06-18): `initialize` opens, and mints the session
//!   id a hookless host is known by (`session`).
//! - **`PerRequest`** (2026-07-28): no opening and no session. A request
//!   names its version, client and capabilities in `params._meta` and repeats
//!   version, method and tool name in headers; `server/discover` says what
//!   `initialize` said. A hookless host is known by its client name.
//!
//! A request is of the revision its own `_meta` names; one that names none is
//! of the handshake's, as every request was before (the plugin's hooks and
//! `curl` send a bare `tools/call`).
//!
//! Who may call, and what they see, is decided before and apart from this
//! (`post_handler`: `origin_allowed`, `view_of`): no revision widens it.

use super::session::{self, McpSession};
use crate::mcp_revision::{code, decode, header, meta, meta_of, mirrored, Revision};
use crate::memory_host::caller::Caller;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use serde_json::{json, Value};

/// How long a client may keep the tool list or the server text without
/// asking again. Both change only with the engine's version.
const FRESH_MS: u64 = 60_000;

/// What a client can ask of the door.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Method {
    Initialize,
    Discover,
    Ping,
    ListTools,
    CallTool,
}

/// The revision `body` speaks, or the JSON-RPC error that refuses it (HTTP
/// 400): a version the door does not speak, a `_meta` without what the
/// revision requires, or headers that say something else than the body.
pub(super) fn revision_of(headers: &HeaderMap, body: &Value) -> Result<Revision, Value> {
    if body.get("id").is_none() {
        // A notification: nothing answers it, so nothing differs.
        return Ok(Revision::Handshake);
    }
    let refuse = |code: i64, message: String| Err(rpc_error(&body["id"], code, message));
    let in_header = only(headers, header::VERSION);
    let Some(said) = meta_of(body, meta::VERSION) else {
        return match in_header.and_then(Revision::named) {
            Some(Revision::PerRequest) => refuse(
                code::INVALID_PARAMS,
                format!("_meta needs {}", meta::VERSION),
            ),
            Some(Revision::Handshake) | None => Ok(Revision::Handshake),
        };
    };
    let Some(said) = said.as_str() else {
        return refuse(
            code::INVALID_PARAMS,
            format!("{} must be a string", meta::VERSION),
        );
    };
    if in_header.is_some_and(|h| h != said) {
        return refuse(code::HEADER_MISMATCH, mismatch(header::VERSION));
    }
    match Revision::named(said) {
        None => {
            let mut error = rpc_error(
                &body["id"],
                code::UNSUPPORTED_VERSION,
                "Unsupported protocol version".into(),
            );
            error["error"]["data"] =
                json!({ "supported": Revision::versions(), "requested": said });
            Err(error)
        }
        Some(Revision::Handshake) => Ok(Revision::Handshake),
        Some(Revision::PerRequest) => {
            for (name, value) in mirrored(body) {
                // Compared as read, so either spelling of a value passes.
                if only(headers, name).and_then(decode) != decode(&value) {
                    return refuse(code::HEADER_MISMATCH, mismatch(name));
                }
            }
            if !meta_of(body, meta::CLIENT_CAPABILITIES).is_some_and(Value::is_object) {
                return refuse(
                    code::INVALID_PARAMS,
                    format!("_meta needs {}", meta::CLIENT_CAPABILITIES),
                );
            }
            Ok(Revision::PerRequest)
        }
    }
}

fn mismatch(name: &str) -> String {
    format!("Header mismatch: {name} is missing or does not match the body")
}

/// The one value of header `name`; `None` when it is absent, sent twice or
/// not plain text.
fn only<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut all = headers.get_all(name).iter();
    let first = all.next()?;
    if all.next().is_some() {
        return None;
    }
    first.to_str().ok()
}

/// What the door does by revision.
pub(super) trait AtTheDoor {
    /// The method `name` is in this revision.
    fn method(self, name: &str) -> Option<Method>;
    /// `result` of `method` as this revision writes it.
    fn result(self, method: Method, result: Value) -> Value;
    /// The HTTP status `response` goes out with.
    fn status(self, response: &Value) -> StatusCode;
    /// Who a call that names no writer of its own is stamped with.
    fn writer(self, headers: &HeaderMap, body: &Value, caller: &Caller) -> Option<McpSession>;
    /// The session id this request is answered with.
    fn minted(self, body: &Value) -> Option<HeaderValue>;
}

impl AtTheDoor for Revision {
    fn method(self, name: &str) -> Option<Method> {
        match (self, name) {
            (Self::Handshake, "initialize") => Some(Method::Initialize),
            (Self::Handshake, "ping") => Some(Method::Ping),
            (Self::PerRequest, "server/discover") => Some(Method::Discover),
            (_, "tools/list") => Some(Method::ListTools),
            (_, "tools/call") => Some(Method::CallTool),
            _ => None,
        }
    }

    fn result(self, method: Method, mut result: Value) -> Value {
        if self == Self::Handshake {
            return result;
        }
        result["resultType"] = json!("complete");
        result["_meta"][meta::SERVER] = server_info();
        if matches!(method, Method::Discover | Method::ListTools) {
            result["ttlMs"] = json!(FRESH_MS);
            // What a caller sees is its own view: never shared with another.
            result["cacheScope"] = json!("private");
        }
        result
    }

    fn status(self, response: &Value) -> StatusCode {
        match self {
            Self::PerRequest if response["error"]["code"] == code::METHOD_NOT_FOUND => {
                StatusCode::NOT_FOUND
            }
            Self::PerRequest | Self::Handshake => StatusCode::OK,
        }
    }

    fn writer(self, headers: &HeaderMap, body: &Value, caller: &Caller) -> Option<McpSession> {
        match self {
            Self::Handshake => session::of(headers),
            Self::PerRequest => {
                let client = meta_of(body, meta::CLIENT)?.get("name")?.as_str()?;
                let machine = match caller {
                    Caller::Machine(device) => Some(device.id.as_str()),
                    Caller::Owner | Caller::Phone(_) | Caller::Unknown => None,
                };
                session::of_client(client, machine)
            }
        }
    }

    fn minted(self, body: &Value) -> Option<HeaderValue> {
        let opens =
            body["method"].as_str().and_then(|m| self.method(m)) == Some(Method::Initialize);
        if !opens {
            return None;
        }
        let client = body["params"]["clientInfo"]["name"].as_str();
        HeaderValue::from_str(&session::mint(client)).ok()
    }
}

fn server_info() -> Value {
    json!({ "name": "linggen", "title": "Linggen", "version": env!("CARGO_PKG_VERSION") })
}

/// `initialize`: the version it settles on is the door's, whatever was asked.
pub(super) fn initialize_result(instructions: &str) -> Value {
    json!({
        "protocolVersion": Revision::Handshake.version(),
        "capabilities": { "tools": {} },
        "serverInfo": server_info(),
        "instructions": instructions,
    })
}

/// `server/discover`: what `initialize` says, without opening anything.
pub(super) fn discover_result(instructions: &str) -> Value {
    json!({
        "supportedVersions": Revision::versions(),
        "capabilities": { "tools": {} },
        "instructions": instructions,
    })
}

pub(super) fn rpc_error(id: &Value, code: i64, message: String) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
#[path = "protocol_tests.rs"]
mod tests;
