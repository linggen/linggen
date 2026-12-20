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
const OPS: [&str; 5] = ["read", "ask", "remember", "drop", "answer"];

pub struct TextSideTool;
#[async_trait]
impl Tool for TextSideTool {
    // The turn's own text side.
    fn reaches_host(&self) -> bool {
        false
    }
    fn name(&self) -> &'static str {
        TEXT_SIDE
    }
    fn description(&self) -> &'static str {
        "In a live talk, reach your text side: you, on the stronger model with all your tools, \
         working beside the talk. op: read (what it is doing and has found), ask (what they \
         asked for: look up, change, make), remember (what they asked you to keep), drop (an \
         ask they no longer want, by its id), answer (a question it has open on their \
         screen, with the choice they said aloud). `taken aN` means handed over, not done: \
         say you are on it, never that it is done, until your text side tells you it is."
    }
    fn card(&self) -> Option<Card> {
        Some(Card {
            line: "Your text side (you, all tools): read what it does; ask it for work (taken is not done: never say done before it says so); remember what to keep; drop an ask; answer its question.",
            args: const { &[
                CardArg::needed("op", "string", "read, ask, remember, drop or answer"),
                CardArg::may("what", "string", "for ask and remember: what they want, in their words"),
                CardArg::may("id", "string", "for drop: the ask's id, such as a57"),
                CardArg::may("card", "string", "for answer: the question's card, such as card-1f3a…"),
                CardArg::may("choice", "string", "for answer: the choice they said, exactly as written"),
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
                "op": {"type": "string", "enum": OPS, "description": "read, ask, remember, drop or answer."},
                "what": {"type": "string", "description": "For ask and remember: what they want, in their words."},
                "id": {"type": "string", "description": "For drop: the ask's id, such as a57."},
                "card": {"type": "string", "description": "For answer: the question's card, such as card-1f3a…"},
                "choice": {"type": "string", "description": "For answer: the choice they said aloud, exactly as written."}
            },
            "required": ["op"]
        })
    }
    fn legacy_schema_entry(&self) -> Value {
        json!({
            "name": TEXT_SIDE,
            "args": {"op": "read|ask|remember|drop|answer", "what": "string?", "id": "string?", "card": "string?", "choice": "string?"},
            "returns": "the view, taken aN (handed over, not yet done), dropped, or answered",
            "notes": "A live voice reaches her text side."
        })
    }
    async fn execute(&self, _tools: &Tools, _call: ToolCall) -> Result<ToolResult> {
        bail!("text_side is answered by a live talk's own door, not here")
    }
}
