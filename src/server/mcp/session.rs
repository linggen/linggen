//! Who is calling: the door's stamp for a host whose calls carry none of
//! their own (Cursor, any host without a Linggen hook). Which of the two
//! ways below a request is known by goes with its MCP revision
//! (`protocol::AtTheDoor::writer`).
//!
//! **By its session** ([`of`], revisions with a handshake). The door mints an `Mcp-Session-Id` at `initialize` (the streamable-HTTP
//! session header; the client sends it back on every later request). The id
//! carries the client's own name from `initialize`'s `clientInfo.name`, so
//! nothing is kept here and an engine restart forgets nothing: a client
//! still sending its id after a restart is still the same session.
//!
//! **By its client** ([`of_client`], 2026-07-28 on). That revision has no
//! session and gives a request nothing that tells two conversations of one
//! host apart: only `clientInfo.name`. So the host itself is the writer —
//! `cursor`, or `cursor@<device>` from another computer. A claim still names
//! the host and still holds against every other host; two windows of the same
//! host on one computer are one writer, and do not hold a task from each
//! other. The refusal then names the host alone (`ling_mem`
//! `ops::memory::claim::short`, which reads this shape).
//!
//! On a call whose branch the host stamps with a writer (memory's catalogue
//! decides which: `Branch::host_fills`, the same reading the plugin hooks
//! and the engine's own agents follow) and whose arguments name no
//! `writer_session`, the door fills `writer_session` (the session) and
//! `writer_host` (the client): the claim on a task (`ling_mem`
//! `ops::memory::claim`) then sees this session as it sees a hooked one. A
//! call that already names its writer (the Claude Code, Codex and
//! Antigravity hooks) is left as it is. A request with no id, or an id
//! not of the door's shape, gets no stamp: it writes as "no session", as
//! every host did before.
//!
//! Not a guard against the model: at this door a writer a model types
//! itself survives (only a blank one is replaced), as the hooks' own stamp
//! does; the hooks take a model's value off before the call reaches here.

use axum::http::HeaderMap;
use ling_mem::catalog::Branch;
use serde_json::Value;

/// The streamable-HTTP session header.
pub(super) const HEADER: &str = "mcp-session-id";

/// The longest client name kept: `clientInfo.name` is the client's to say.
const MAX_CLIENT: usize = 40;

/// The writer a request is known as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct McpSession {
    /// The session's own part of the id, or the host itself where there is
    /// no session: what `writer_session` holds.
    session: String,
    /// The client's name, as it gave it: what `writer_host` holds.
    client: String,
}

/// A new session id for a client that named itself `client_name` at
/// `initialize`: `<32 hex>.<client>`, visible ASCII as the header asks.
pub(super) fn mint(client_name: Option<&str>) -> String {
    let session = uuid::Uuid::new_v4().simple().to_string();
    format!("{session}.{}", client_word(client_name))
}

/// The client's name as one plain word: lower case, `[a-z0-9_-]`, at most
/// [`MAX_CLIENT`] characters; `mcp` when it gave none.
fn client_word(name: Option<&str>) -> String {
    let word: String = name
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .take(MAX_CLIENT)
        .collect();
    let word = word.trim_matches('-');
    if word.is_empty() {
        "mcp".to_string()
    } else {
        word.to_string()
    }
}

/// The session a request names, if its id is of the door's shape.
pub(super) fn of(headers: &HeaderMap) -> Option<McpSession> {
    let id = headers.get(HEADER)?.to_str().ok()?;
    parse(id)
}

/// The client itself as the writer, on `machine` when it is another
/// computer; `None` for a client that gave no name.
pub(super) fn of_client(name: &str, machine: Option<&str>) -> Option<McpSession> {
    if name.trim().is_empty() {
        return None;
    }
    let client = client_word(Some(name));
    let session = match machine {
        Some(device) => format!("{client}@{device}"),
        None => client.clone(),
    };
    Some(McpSession { session, client })
}

fn parse(id: &str) -> Option<McpSession> {
    let (session, client) = id.trim().split_once('.')?;
    let hex = session.len() == 32 && session.chars().all(|c| c.is_ascii_hexdigit());
    if !hex || client.is_empty() || client_word(Some(client)) != client {
        return None;
    }
    Some(McpSession {
        session: session.to_string(),
        client: client.to_string(),
    })
}

/// Whether the call names `field`: a blank value names nothing, as the
/// store reads it (`claim::Writer::of`).
fn names(args: &Value, field: &str) -> bool {
    args.get(field)
        .and_then(Value::as_str)
        .is_some_and(|v| !v.trim().is_empty())
}

/// Fill the writer on a call of `branch` that names none, from `session`.
/// The one place the door decides this; nothing here names a tool.
pub(super) fn stamp_writer<D: Copy + 'static>(
    session: Option<&McpSession>,
    branch: &Branch<D>,
    args: &mut Value,
) {
    let Some(session) = session else {
        return;
    };
    if !branch.host_fills("writer_session", args) || names(args, "writer_session") {
        return;
    }
    let host = branch.host_fills("writer_host", args) && !names(args, "writer_host");
    let Some(obj) = args.as_object_mut() else {
        return;
    };
    obj.insert(
        "writer_session".into(),
        Value::String(session.session.clone()),
    );
    if host {
        obj.insert("writer_host".into(), Value::String(session.client.clone()));
    }
}

#[cfg(test)]
impl McpSession {
    pub(super) fn of_id(id: &str) -> Option<Self> {
        parse(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minted_id_reads_back_as_its_client() {
        let id = mint(Some("Cursor Agent"));
        let read = parse(&id).unwrap();
        assert_eq!(read.client, "cursor-agent");
        assert_eq!(read.session.len(), 32);
        assert_ne!(parse(&mint(Some("cursor"))).unwrap().session, read.session);
        assert_eq!(parse(&mint(None)).unwrap().client, "mcp");
        assert_eq!(parse(&mint(Some("  ¡¡  "))).unwrap().client, "mcp");
    }

    #[test]
    fn a_client_without_a_session_is_its_own_writer() {
        let here = of_client("Cursor Agent", None).unwrap();
        assert_eq!(
            (here.session.as_str(), here.client.as_str()),
            ("cursor-agent", "cursor-agent")
        );
        let there = of_client("Cursor Agent", Some("d1")).unwrap();
        assert_eq!(
            (there.session.as_str(), there.client.as_str()),
            ("cursor-agent@d1", "cursor-agent")
        );
        assert_eq!(of_client("  ", None), None);
    }

    #[test]
    fn an_id_not_of_the_doors_shape_is_no_session() {
        for id in [
            "",
            "abc",
            "abc.cursor",
            &format!("{}.", "a".repeat(32)),
            &format!("{}.Cur sor", "a".repeat(32)),
        ] {
            assert_eq!(parse(id), None, "{id}");
        }
    }
}
