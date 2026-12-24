//! `hang_up`: Ling ends the open talk herself, when they ask or say goodbye
//! to her (doc/session.md § She hangs up). Whether a line is a goodbye to her
//! is the model's to judge, by [`HANG_UP_WHEN`]; no code reads their words.
//!
//! The talk's page ends it, as its own button does, once her goodbye was
//! heard (`shared/live-talk.js`): it sees the call. Here it is only said
//! whether such a talk is open. Held by a live voice and by whoever may tell
//! one (`turn_place::toolset`): in Work mode the session's own model talks.

use super::super::{ToolCall, ToolResult, Tools};
use super::{Card, Tool};
use crate::engine::permission::PermissionMode;
use anyhow::{bail, Result};
use async_trait::async_trait;
use serde_json::{json, Value};

/// The tool's name, read by the page that ends the talk.
pub const HANG_UP: &str = "hang_up";

/// When she hangs up. The phone's tool says the same words (linggen-mobile
/// `hang_up_tool.dart`, held to `src/server/chat/session_cases.json`).
pub const HANG_UP_WHEN: &str = "End this talk: call it when they ask to hang up or clearly say goodbye to you. Not for a goodbye quoted, practised or for someone else, nor \"stop\" or \"wait\". Unsure: ask first.";

/// What it answers: the goodbye is still hers to say.
pub const HANG_UP_TAKEN: &str = "the line closes by itself once you are heard. Say one short goodbye now, if you have not, and nothing else.";

pub struct HangUpTool;
#[async_trait]
impl Tool for HangUpTool {
    // The turn's own talk.
    fn reaches_host(&self) -> bool {
        false
    }
    fn name(&self) -> &'static str {
        HANG_UP
    }
    fn description(&self) -> &'static str {
        HANG_UP_WHEN
    }
    fn card(&self) -> Option<Card> {
        Some(Card { line: HANG_UP_WHEN, args: &[] })
    }
    /// The lowest: ending a talk never waits for a yes.
    fn tier(&self) -> PermissionMode {
        PermissionMode::Chat
    }
    fn args_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }
    fn legacy_schema_entry(&self) -> Value {
        json!({"name": HANG_UP, "args": {}, "returns": "taken, or why not", "notes": HANG_UP_WHEN})
    }
    async fn execute(&self, tools: &Tools, _call: ToolCall) -> Result<ToolResult> {
        let open = tools
            .get_manager()
            .zip(tools.session_id.as_deref())
            .is_some_and(|(manager, sid)| manager.global_sessions.running_places.can_hang_up(sid));
        if !open {
            bail!("no talk is open that you can end: they end it with its own button");
        }
        Ok(ToolResult::Success(HANG_UP_TAKEN.to_string()))
    }
}
