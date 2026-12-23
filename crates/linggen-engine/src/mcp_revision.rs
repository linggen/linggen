//! The MCP revisions Linggen speaks, and what a request of each carries: the
//! one place both sides read — the door other agents call
//! (`src/server/mcp/protocol.rs`, which decides what a request's revision
//! changes there) and Linggen's own client of other servers (`mcp_client`).
//!
//! Source: modelcontextprotocol.io/specification/2026-07-28 — `changelog`,
//! `basic/versioning`, `basic/transports/streamable-http`.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Map, Value};

/// How a client and a server agree on what they speak.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revision {
    /// `initialize` opens a session; later requests say nothing of
    /// themselves. The spec calls these revisions legacy.
    Handshake,
    /// No opening and no session: every request names its version, its client
    /// and what the client can do, in `params._meta`. The spec calls these
    /// modern.
    PerRequest,
}

impl Revision {
    /// Newest first: the order a client is told them in.
    pub const ALL: [Self; 2] = [Self::PerRequest, Self::Handshake];

    pub const fn version(self) -> &'static str {
        match self {
            Self::Handshake => "2025-06-18",
            Self::PerRequest => "2026-07-28",
        }
    }

    /// The revision `version` names, if Linggen speaks it.
    pub fn named(version: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.version() == version)
    }

    /// The versions Linggen speaks, as both sides write them.
    pub fn versions() -> Vec<&'static str> {
        Self::ALL.iter().map(|r| r.version()).collect()
    }
}

/// The keys of a [`Revision::PerRequest`] message's `_meta`.
pub mod meta {
    pub const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
    pub const CLIENT: &str = "io.modelcontextprotocol/clientInfo";
    pub const CLIENT_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
    pub const SERVER: &str = "io.modelcontextprotocol/serverInfo";
}

/// The headers a [`Revision::PerRequest`] request repeats its body in.
pub mod header {
    pub const VERSION: &str = "mcp-protocol-version";
    pub const METHOD: &str = "mcp-method";
    pub const NAME: &str = "mcp-name";
}

/// The JSON-RPC error codes the two sides use.
pub mod code {
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const HEADER_MISMATCH: i64 = -32020;
    pub const UNSUPPORTED_VERSION: i64 = -32022;
}

/// `_meta.<key>` of a request.
pub fn meta_of<'a>(body: &'a Value, key: &str) -> Option<&'a Value> {
    body.get("params")?.get("_meta")?.get(key)
}

/// The `_meta` Linggen's own client puts on a [`Revision::PerRequest`]
/// request. It can do nothing a server may ask back for, and says so.
pub fn client_meta(client: Value) -> Map<String, Value> {
    Map::from_iter([
        (
            meta::VERSION.to_string(),
            json!(Revision::PerRequest.version()),
        ),
        (meta::CLIENT.to_string(), client),
        (meta::CLIENT_CAPABILITIES.to_string(), json!({})),
    ])
}

/// The headers that repeat `body`: what a client sends and what a server
/// holds the request to. None for a request of an earlier revision.
pub fn mirrored(body: &Value) -> Vec<(&'static str, String)> {
    let Some(version) = meta_of(body, meta::VERSION).and_then(Value::as_str) else {
        return Vec::new();
    };
    let method = body["method"].as_str().unwrap_or_default();
    let mut all = vec![
        (header::VERSION, version.to_string()),
        (header::METHOD, method.to_string()),
    ];
    let named = match method {
        "tools/call" | "prompts/get" => body["params"]["name"].as_str(),
        "resources/read" => body["params"]["uri"].as_str(),
        _ => None,
    };
    if let Some(name) = named {
        all.push((header::NAME, encode(name)));
    }
    all
}

const ENCODED: (&str, &str) = ("=?base64?", "?=");

/// `value` as a header carries it: itself when it is plain ASCII, else in the
/// spec's Base64 wrapping.
fn encode(value: &str) -> String {
    let plain = value.bytes().all(|b| (0x20..0x7f).contains(&b)) && value.trim() == value;
    if plain && unwrapped(value).is_none() {
        return value.to_string();
    }
    format!("{}{}{}", ENCODED.0, STANDARD.encode(value), ENCODED.1)
}

/// The value a header carries, its Base64 wrapping taken off; `None` when it
/// is wrapped and does not read.
pub fn decode(value: &str) -> Option<String> {
    match unwrapped(value) {
        Some(inner) => String::from_utf8(STANDARD.decode(inner).ok()?).ok(),
        None => Some(value.to_string()),
    }
}

fn unwrapped(value: &str) -> Option<&str> {
    value.strip_prefix(ENCODED.0)?.strip_suffix(ENCODED.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_reads_back_as_its_revision() {
        for r in Revision::ALL {
            assert_eq!(Revision::named(r.version()), Some(r));
        }
        assert_eq!(Revision::named("1900-01-01"), None);
        assert_eq!(Revision::versions(), ["2026-07-28", "2025-06-18"]);
    }

    /// The spec's own examples of a value that does not go as it is.
    #[test]
    fn a_header_value_survives_the_wrapping() {
        assert_eq!(encode("us-west1"), "us-west1");
        assert_eq!(encode(" padded "), "=?base64?IHBhZGRlZCA=?=");
        assert_eq!(encode("line1\nline2"), "=?base64?bGluZTEKbGluZTI=?=");
        assert_eq!(
            encode("=?base64?literal?="),
            "=?base64?PT9iYXNlNjQ/bGl0ZXJhbD89?="
        );
        for value in ["us-west1", " padded ", "Hello, 世界", "=?base64?literal?="] {
            assert_eq!(decode(&encode(value)).as_deref(), Some(value));
        }
        assert_eq!(decode("=?base64?not base64?="), None);
    }

    #[test]
    fn only_a_per_request_body_is_mirrored() {
        let old = json!({"method": "tools/call", "params": {"name": "echo"}});
        assert!(mirrored(&old).is_empty());
        let meta = client_meta(json!({"name": "linggen"}));
        let list = json!({"method": "tools/list", "params": {"_meta": meta}});
        assert_eq!(
            mirrored(&list),
            [
                (header::VERSION, "2026-07-28".into()),
                (header::METHOD, "tools/list".into())
            ]
        );
        let call = json!({"method": "tools/call", "params": {"name": "echo", "_meta": meta}});
        assert_eq!(mirrored(&call)[2], (header::NAME, "echo".to_string()));
    }
}
