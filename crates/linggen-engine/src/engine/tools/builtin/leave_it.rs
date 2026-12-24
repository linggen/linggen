//! leave_it — keep that the person wants a matter left alone
//! (`leave_alone`; the phone has the same tool, `yinyue_tools.dart`). Which
//! turns hold it: `AgentEngine::keeps_a_no`. Whether they asked is read from
//! their own words (`leave_alone::leave`), never taken from the model.

use super::super::{ToolCall, ToolResult, Tools};
use super::Tool;
use crate::account::preferred;
use crate::engine::events::ServerEvent;
use crate::engine::permission::PermissionMode;
use crate::engine::side::Side;
use crate::leave_alone::{self, No, NotKept, TheirLines};
use crate::state_fs::row_author::is_engine_prompt;
use crate::state_fs::sessions::ChatMsg;
use anyhow::Result;
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};

/// How many of their newest lines are read back.
const LINES_READ: usize = 3;

#[derive(Deserialize)]
struct Args {
    topic: String,
    #[serde(default)]
    names: Vec<String>,
    #[serde(default)]
    how: String,
}

pub struct LeaveItTool;
#[async_trait]
impl Tool for LeaveItTool {
    // The list is this Mac's account's.
    fn reaches_host(&self) -> bool {
        true
    }
    fn name(&self) -> &'static str {
        leave_alone::TOOL
    }
    fn description(&self) -> &'static str {
        "They do not want you to bring a thing up: call this, then say so in a few words, \
         without asking why. Also when they no longer want to be asked about it. Not for \
         「别提了」 as a sigh that goes on to tell you, nor for a complaint."
    }
    fn tier(&self) -> PermissionMode {
        PermissionMode::Read
    }
    fn args_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "topic": { "type": "string", "description": "The thing, two or three words; never why." },
                "names": { "type": "array", "items": { "type": "string" }, "description": "Every short name it goes by, in Chinese and in English, without whose: [\"妈妈\", \"母亲\", \"mum\", \"mother\"]; never the name of the person you talk with." },
                "how": { "type": "string", "enum": ["never", "not_now"], "description": "not_now: they say now, today, 「先别」, 「现在」; never: for good, 「别再」, 「以后」." }
            },
            "required": ["topic", "names", "how"]
        })
    }
    fn legacy_schema_entry(&self) -> Value {
        json!({
            "name": leave_alone::TOOL,
            "args": { "topic": "string", "names": "string[]", "how": "never|not_now" },
            "returns": "whether it was kept",
            "notes": "Only when they ask you not to bring a thing up; not for a sigh or a complaint."
        })
    }
    async fn execute(&self, tools: &Tools, call: ToolCall) -> Result<ToolResult> {
        let said = |text: &str| Ok(ToolResult::Success(text.to_string()));
        let args: Args = match serde_json::from_value(call.args) {
            Ok(args) => args,
            Err(e) => return said(&format!("error: nothing kept: {e}")),
        };
        let (Some(who), Some(theirs)) = (tools.data_account(), tools.their_lines()) else {
            return said("error: nothing kept: nobody asked you for it on this turn.");
        };
        let topic = args.topic.trim();
        // Their own name is in every line to them.
        let own = preferred::known(&who).unwrap_or_default().to_lowercase();
        let names: Vec<String> = args
            .names
            .into_iter()
            .filter(|n| n.trim().to_lowercase() != own)
            .collect();
        // A model writes "now" for "not_now".
        let no = if args.how.contains("now") {
            No::NotNow
        } else {
            No::Never
        };
        let kept = leave_alone::leave(&who, &theirs, (topic, &names, no));
        if let (Ok(true), Some(bridge)) = (&kept, tools.ask_user_bridge()) {
            let _ = bridge
                .events_tx
                .send(ServerEvent::LeaveAloneChanged { account: who });
        }
        said(match (kept, no) {
            (Ok(_), No::NotNow) => "kept: you will not bring it up until they do.",
            (Ok(_), _) => "kept: you will not bring it up again, until they say that it can be talked about again.",
            (Err(NotKept::NotAsked), _) => "error: nothing kept: their last line does not ask you to leave a thing alone. Answer what they said, and do not say that you will not bring it up.",
            (Err(NotKept::Already), _) => "not changed: they asked for that before, and it is still left alone. Do not say that it is open.",
            (Err(NotKept::Opened), _) => "not changed: their line says that it may be talked about again, and it is open now. Say that it is open.",
            (Err(NotKept::NoName), _) => "error: nothing kept: call it again with the names of the thing itself, in Chinese and in English.",
            (Err(NotKept::NotWritten), _) => "error: nothing kept: it could not be written. Tell them.",
        })
    }
}

impl Tools {
    /// The person's own newest lines in this session, for a turn that answers
    /// them: their own, or a look beside their live talk. `None` on any other
    /// turn. What another device handed over, and what the engine wrote in
    /// their place, are not their lines.
    pub(crate) fn their_lines(&self) -> Option<TheirLines> {
        let beside_a_talk =
            self.look.is_some() && !self.delegated_session && self.delegation_depth() == 0;
        if !self.answers_a_person() && !beside_a_talk {
            return None;
        }
        let (session, manager) = (self.session_id.as_deref()?, self.get_manager()?);
        let theirs = |row: &ChatMsg| {
            row.author().is_person()
                && row.via.is_none()
                && !row.is_observation
                && !is_engine_prompt(&row.from_id, &row.content)
        };
        let rows = manager
            .global_sessions
            .newest_rows(session, LINES_READ, theirs)
            .ok()?;
        let aloud = rows
            .last()
            .is_some_and(|row| row.heard || row.side() == Side::Voice);
        let lines = rows.into_iter().map(|row| row.content).collect();
        Some(TheirLines { lines, aloud })
    }
}
