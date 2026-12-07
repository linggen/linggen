//! `text_side`: a live voice's one way to her text side
//! (design-one-agent-many-models § 5.1). Here it is only a definition and a
//! card, so the voice is offered it; the call is answered at the talk's own
//! door (`server::live_talk::text_side`) and never reaches the engine's
//! loop. Only a live voice holds it (`AgentEngine::is_withheld`).

use super::super::{ToolCall, ToolResult, Tools};
use super::{Card, CardArg, Tool};
use crate::engine::permission::PermissionMode;
use anyhow::{bail, Result};
use async_trait::async_trait;
use serde_json::{json, Value};

/// The tool's name, read by the door that answers it and the view that
/// reads its rows.
pub const TEXT_SIDE: &str = "text_side";

/// What she asks of it: the door's closed set.
const OPS: [&str; 4] = ["read", "ask", "remember", "drop"];

pub struct TextSideTool;
#[async_trait]
impl Tool for TextSideTool {
    fn name(&self) -> &'static str {
        TEXT_SIDE
    }
    fn description(&self) -> &'static str {
        "In a live talk, reach your text side: you, on the stronger model with all your tools, \
         working beside the talk. op: read (what it is doing and has found), ask (what they \
         asked for: look up, change, make), remember (what they asked you to keep), drop (an \
         ask they no longer want, by its id)."
    }
    fn card(&self) -> Option<Card> {
        Some(Card {
            line: "Your text side: you, with all your tools. read what it is doing; ask it for work; remember what they ask you to keep; drop an ask.",
            args: const { &[
                CardArg::needed("op", "string", "read, ask, remember or drop"),
                CardArg::may("what", "string", "for ask and remember: what they want, in their words"),
                CardArg::may("id", "string", "for drop: the ask's id, such as a57"),
            ] },
        })
    }
    /// The lowest: were it ever judged, it would never wait for a yes.
    fn tier(&self) -> PermissionMode {
        PermissionMode::Chat
    }
    fn args_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "op": {"type": "string", "enum": OPS, "description": "read, ask, remember or drop."},
                "what": {"type": "string", "description": "For ask and remember: what they want, in their words."},
                "id": {"type": "string", "description": "For drop: the ask's id, such as a57."}
            },
            "required": ["op"]
        })
    }
    fn legacy_schema_entry(&self) -> Value {
        json!({
            "name": TEXT_SIDE,
            "args": {"op": "read|ask|remember|drop", "what": "string?", "id": "string?"},
            "returns": "the view, taken aN, or dropped",
            "notes": "A live voice reaches her text side."
        })
    }
    async fn execute(&self, _tools: &Tools, _call: ToolCall) -> Result<ToolResult> {
        bail!("text_side is answered by a live talk's own door, not here")
    }
}
