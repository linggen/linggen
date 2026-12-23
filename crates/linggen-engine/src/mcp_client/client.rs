//! One connected server: the handshake, what it offers, and calling it.
//!
//! A server is opened with `initialize`, which every server before 2026-07-28
//! and one that speaks both takes. One that refuses it is asked
//! `server/discover` (that revision has no opening), and from then on every
//! request carries what the revision asks (`mcp_revision`).
//!
//! Not done: a tool that asks for its arguments in headers (`x-mcp-header`)
//! is called without them, and such a server refuses the call.

use super::config::{McpServerConfig, Transport as TransportKind};
use super::transport::{refused, HttpTransport, StdioTransport, Transport};
use crate::mcp_revision::{client_meta, Revision};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

/// What this engine tells a server about itself.
const CLIENT_NAME: &str = "linggen";

/// A bound on `tools/list` pages, so a server repeating its cursor cannot
/// hold discovery forever.
const MAX_TOOL_PAGES: usize = 50;

/// One tool a server offers.
#[derive(Debug, Clone, PartialEq)]
pub struct McpTool {
    /// The name the server knows it by — what goes back on `tools/call`.
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

pub struct McpClient {
    transport: Arc<dyn Transport>,
    next_id: AtomicI64,
    /// What this server speaks, settled when it was opened.
    revision: Revision,
    /// A server's own guidance, from `initialize` or `server/discover`. This is how a server ships
    /// its doctrine to the agent instead of the host hand-copying it — which
    /// is the whole reason phase 2 collapses the memory protocol's duplicated
    /// surfaces.
    instructions: Option<String>,
}

impl McpClient {
    /// Connect and handshake. Errors here mean "this server is unavailable",
    /// never "the turn failed" — the caller reports and carries on.
    pub async fn connect(cfg: &McpServerConfig) -> Result<Self> {
        let transport: Arc<dyn Transport> = match cfg.transport().map_err(anyhow::Error::msg)? {
            TransportKind::Stdio { command, args, env } => {
                Arc::new(StdioTransport::spawn(&command, &args, &env).await?)
            }
            TransportKind::Http { url, headers } => Arc::new(HttpTransport::new(url, headers)?),
        };
        let mut client = Self {
            transport,
            next_id: AtomicI64::new(1),
            revision: Revision::Handshake,
            instructions: None,
        };
        client.open().await?;
        Ok(client)
    }

    fn id(&self) -> i64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// One request in this server's revision, and its result.
    async fn request(&self, method: &str, mut params: Value) -> Result<Value> {
        if self.revision == Revision::PerRequest {
            params["_meta"] = Value::Object(client_meta(client_info()));
        }
        let mut body = json!({ "jsonrpc": "2.0", "id": self.id(), "method": method });
        if !params.is_null() {
            body["params"] = params;
        }
        let result = self.transport.request(body).await?;
        // Absent before 2026-07-28. Anything else is a question back, and we
        // told the server we answer none.
        match result.get("resultType").and_then(Value::as_str) {
            None | Some("complete") => Ok(result),
            Some(other) => bail!("the server answered `{other}`, which Linggen does not support"),
        }
    }

    async fn open(&mut self) -> Result<()> {
        let Err(first) = self.initialize().await else {
            return Ok(());
        };
        if !refused(&first) {
            return Err(first);
        }
        self.revision = Revision::PerRequest;
        // A server that has no discovery either: its first no is the reason.
        self.discover().await.map_err(|second| {
            tracing::debug!("MCP server/discover: {second:#}");
            first
        })
    }

    async fn discover(&mut self) -> Result<()> {
        let result = self.request("server/discover", Value::Null).await?;
        let speaks = result["supportedVersions"]
            .as_array()
            .is_some_and(|all| all.iter().any(|v| v == self.revision.version()));
        if !speaks {
            bail!("the server speaks {}", result["supportedVersions"]);
        }
        self.keep_instructions(&result);
        Ok(())
    }

    fn keep_instructions(&mut self, opened: &Value) {
        self.instructions = opened
            .get("instructions")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
    }

    async fn initialize(&mut self) -> Result<()> {
        let params = json!({
            "protocolVersion": self.revision.version(),
            "capabilities": {},
            "clientInfo": client_info(),
        });
        let result = self
            .request("initialize", params)
            .await
            .context("MCP initialize")?;
        self.keep_instructions(&result);

        // Required by the spec after a successful initialize. A stateless
        // server ignores it; one that wants it would otherwise refuse
        // everything after the handshake.
        let _ = self
            .transport
            .notify(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await;
        Ok(())
    }

    /// The server's own doctrine, if it shipped any.
    pub fn instructions(&self) -> Option<&str> {
        self.instructions.as_deref()
    }

    /// What this server offers, every page of it (`nextCursor`). An empty
    /// list is a legal answer.
    pub async fn list_tools(&self) -> Result<Vec<McpTool>> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_TOOL_PAGES {
            let params = cursor
                .take()
                .map_or(Value::Null, |c| json!({ "cursor": c }));
            let result = self
                .request("tools/list", params)
                .await
                .context("MCP tools/list")?;
            if let Some(page) = result.get("tools").and_then(Value::as_array) {
                tools.extend(page.iter().cloned());
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|c| !c.is_empty())
                .map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(tools
            .into_iter()
            .filter_map(|t| {
                let name = t.get("name")?.as_str()?.to_string();
                Some(McpTool {
                    description: t
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    // A tool with no schema takes no arguments; the model
                    // still needs an object to fill in.
                    input_schema: t
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                    name,
                })
            })
            .collect())
    }

    /// Call a tool and return what it produced, flattened to text.
    ///
    /// MCP answers with a list of content blocks, and a tool returning JSON
    /// puts it in a `text` block as a *string* — so a caller that wants
    /// structured data parses this once more. That double encoding is the
    /// protocol's, not ours.
    pub async fn call_tool(&self, name: &str, args: Value) -> Result<String> {
        let result = self
            .request("tools/call", json!({ "name": name, "arguments": args }))
            .await
            .with_context(|| format!("MCP tools/call {name}"))?;

        // `isError` is the server saying the TOOL failed while the CALL
        // succeeded. Surface it as text: the model is what decides what to do
        // about a tool that refused, exactly as with our own tools.
        let text = content_text(&result);
        if result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Ok(format!("error: {text}"));
        }
        Ok(text)
    }
}

fn client_info() -> Value {
    json!({ "name": CLIENT_NAME, "version": env!("CARGO_PKG_VERSION") })
}

/// Flatten MCP content blocks into what a tool result should read like.
fn content_text(result: &Value) -> String {
    let Some(blocks) = result.get("content").and_then(Value::as_array) else {
        // Some servers answer with structured content and no blocks.
        return result
            .get("structuredContent")
            .map(|v| v.to_string())
            .unwrap_or_default();
    };
    blocks
        .iter()
        .filter_map(|b| match b.get("type").and_then(Value::as_str) {
            Some("text") => b.get("text").and_then(Value::as_str).map(str::to_string),
            // Anything not text (images, embedded resources) is named rather
            // than dropped, so a truncated-looking result is explicable.
            Some(other) => Some(format!("[{other} content]")),
            None => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_blocks_flatten_and_others_are_named_not_dropped() {
        let r = json!({"content":[
            {"type":"text","text":"first"},
            {"type":"image","data":"…"},
            {"type":"text","text":"second"}
        ]});
        assert_eq!(content_text(&r), "first\n[image content]\nsecond");
    }

    #[test]
    fn structured_content_survives_when_there_are_no_blocks() {
        let r = json!({"structuredContent":{"rows":2}});
        assert_eq!(content_text(&r), r#"{"rows":2}"#);
    }

    /// A server that answers `tools/list` in pages: three tools over two.
    struct Paged;

    #[async_trait::async_trait]
    impl Transport for Paged {
        async fn request(&self, body: Value) -> Result<Value> {
            let tool = |n: &str| json!({"name": n, "inputSchema": {"type": "object"}});
            Ok(
                match body.pointer("/params/cursor").and_then(Value::as_str) {
                    None => json!({"tools": [tool("a"), tool("b")], "nextCursor": "p2"}),
                    Some("p2") => json!({"tools": [tool("c")]}),
                    Some(other) => anyhow::bail!("unknown cursor {other}"),
                },
            )
        }
        async fn notify(&self, _body: Value) -> Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn discovery_reads_every_page() {
        let client = McpClient {
            transport: Arc::new(Paged),
            next_id: AtomicI64::new(1),
            revision: Revision::Handshake,
            instructions: None,
        };
        let names: Vec<String> = client
            .list_tools()
            .await
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(names, ["a", "b", "c"]);
    }

    /// A server on a free port answering each request with `answer`; keeps
    /// the methods it was asked.
    async fn serve(
        answer: fn(&axum::http::HeaderMap, &Value) -> (u16, Value),
    ) -> (McpServerConfig, Arc<std::sync::Mutex<Vec<String>>>) {
        use axum::{extract::Json, http::StatusCode, routing::post, Router};
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = asked.clone();
        let app = Router::new().route(
            "/mcp",
            post(
                move |headers: axum::http::HeaderMap, Json(body): Json<Value>| async move {
                    seen.lock()
                        .unwrap()
                        .push(body["method"].as_str().unwrap_or_default().to_string());
                    let (status, said) = answer(&headers, &body);
                    (StatusCode::from_u16(status).unwrap(), Json(said))
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        (
            McpServerConfig {
                url: Some(url),
                ..Default::default()
            },
            asked,
        )
    }

    /// A server of 2026-07-28 alone: it holds every request to its headers.
    fn modern_only(headers: &axum::http::HeaderMap, body: &Value) -> (u16, Value) {
        let want = crate::mcp_revision::mirrored(body);
        let whole = want.len() >= 2
            && want
                .iter()
                .all(|(n, v)| headers.get(*n).is_some_and(|h| h == v.as_str()));
        if !whole {
            return (
                400,
                json!({"jsonrpc": "2.0", "id": body["id"], "error": {"code": -32020, "message": "Header mismatch"}}),
            );
        }
        let result = match body["method"].as_str().unwrap() {
            "server/discover" => {
                json!({"supportedVersions": ["2026-07-28"], "instructions": "Be kind."})
            }
            "tools/list" => json!({"tools": [{"name": "echo", "inputSchema": {"type": "object"}}]}),
            "tools/call" if body["params"]["name"] == "ask" => {
                json!({"resultType": "input_required"})
            }
            _ => json!({"content": [{"type": "text", "text": body["params"]["arguments"]["t"]}]}),
        };
        (
            200,
            json!({"jsonrpc": "2.0", "id": body["id"], "result": result}),
        )
    }

    #[tokio::test]
    async fn a_server_without_the_handshake_is_opened_by_discovery() {
        let (cfg, asked) = serve(modern_only).await;
        let client = McpClient::connect(&cfg).await.expect("connect");
        assert_eq!(client.instructions(), Some("Be kind."));
        assert_eq!(client.list_tools().await.unwrap()[0].name, "echo");
        assert_eq!(
            client.call_tool("echo", json!({"t": "hi"})).await.unwrap(),
            "hi"
        );
        let asks = client.call_tool("ask", json!({})).await.unwrap_err();
        assert!(format!("{asks:#}").contains("input_required"), "{asks:#}");
        assert_eq!(
            *asked.lock().unwrap(),
            [
                "initialize",
                "server/discover",
                "tools/list",
                "tools/call",
                "tools/call"
            ]
        );
    }

    /// A server that wants a sign-in, or is failing, is not asked again; one
    /// that knows neither opening is reported by its first answer.
    #[tokio::test]
    async fn only_a_refused_opening_is_tried_the_other_way() {
        for (status, tries) in [(401, 1), (403, 1), (500, 1), (404, 2)] {
            let answer: fn(&axum::http::HeaderMap, &Value) -> (u16, Value) = match status {
                401 => |_, _| (401, json!("sign in")),
                403 => |_, _| (403, json!("no")),
                500 => |_, _| (500, json!("broken")),
                _ => |_, _| (404, json!("nothing here")),
            };
            let (cfg, asked) = serve(answer).await;
            let said = format!(
                "{:#}",
                McpClient::connect(&cfg).await.err().expect("refused")
            );
            assert!(
                said.starts_with(&format!("MCP initialize: HTTP {status}")),
                "{said}"
            );
            assert_eq!(asked.lock().unwrap().len(), tries, "{status}");
        }
    }

    #[test]
    fn no_content_at_all_is_empty_not_a_panic() {
        assert_eq!(content_text(&json!({})), "");
    }

    /// The whole stack against a real server — the hosted memory on a temp
    /// store: handshake, discovery, call.
    #[tokio::test]
    async fn talks_to_a_memory_server() {
        let (url, _store) = crate::mcp_client::test_memory::mcp_url().await;
        let cfg = McpServerConfig {
            url: Some(url),
            ..Default::default()
        };
        let client = McpClient::connect(&cfg).await.expect("connect");

        let tools = client.list_tools().await.expect("tools/list");
        assert!(
            tools.iter().any(|t| t.name == "memory_search"),
            "expected memory_search, got {:?}",
            tools.iter().map(|t| &t.name).collect::<Vec<_>>()
        );

        // Every discovered tool must carry a schema the model can fill in.
        for t in &tools {
            assert_eq!(
                t.input_schema.get("type").and_then(Value::as_str),
                Some("object"),
                "{}",
                t.name
            );
        }

        // A list, not a semantic search: a search loads the embedding model.
        let out = client
            .call_tool("memory_search", json!({ "op": "list", "limit": 1 }))
            .await
            .expect("tools/call");
        assert!(!out.starts_with("error:"), "{out}");
        // Rows come back as JSON inside a text block — the protocol's double
        // encoding, which a structured caller parses once more.
        serde_json::from_str::<Value>(&out).expect("rows should be JSON");
    }
}
