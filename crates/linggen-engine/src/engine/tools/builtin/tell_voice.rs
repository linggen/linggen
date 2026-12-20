//! `tell_voice`: the text side tells its voice, in a live talk, what she
//! should know for her next line (design-one-agent-many-models § 5.2). The
//! call's row is the record: the talk's view reads it (`server::talk_view`)
//! and the talk pushes it to the voice. The tool itself only answers whether
//! a talk is open to hear it.
//!
//! Who holds it is decided once, in `turn_place::toolset`
//! (`AgentEngine::tells_a_voice`): Ling's own text side in a session that
//! takes a live talk, talk or no talk, so the text side's tools do not
//! change as a talk opens and ends.
//!
//! One text is told once in a talk: the same words again are refused
//! ("already told"), so a look that repeats itself never makes her say it
//! twice (design-lesson-quality § 1 (b)). Only a tell taken counts.

use super::super::{ToolCall, ToolResult, Tools};
use super::Tool;
use crate::engine::permission::PermissionMode;
use crate::engine::side::Side;
use anyhow::{bail, Result};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

/// The tool's name, read by the view that reads its rows.
pub const TELL_VOICE: &str = "tell_voice";

/// The kinds of thing told: the view's sections they land in.
const KINDS: [&str; 3] = ["found", "correct", "ask_them"];

/// What a refused repeat answers.
const ALREADY_TOLD: &str = "already told in this talk: she has it";

/// The texts taken in each session's open talk, with that talk's mark
/// (`RunningPlaces::mark_number`): a new talk starts with none.
static TOLD: LazyLock<Mutex<HashMap<String, (u64, HashSet<String>)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Whether `text` is new in the talk `talk` of `session`; when it is, it is
/// kept as told. Case and spacing do not make a text new.
fn first_time(session: &str, talk: u64, text: &str) -> bool {
    let words = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let mut told = TOLD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let kept = told
        .entry(session.to_string())
        .or_insert_with(|| (talk, HashSet::new()));
    if kept.0 != talk {
        *kept = (talk, HashSet::new());
    }
    kept.1.insert(words)
}

#[derive(Deserialize)]
struct Args {
    kind: String,
    text: String,
}

pub struct TellVoiceTool;
#[async_trait]
impl Tool for TellVoiceTool {
    // The turn's own live voice.
    fn reaches_host(&self) -> bool {
        false
    }
    fn name(&self) -> &'static str {
        TELL_VOICE
    }
    fn description(&self) -> &'static str {
        "In a live talk, tell your voice what she should know for her next line: a sentence or \
         two, never the whole result (the detail is in the chat). kind: found (something you \
         recalled, looked up or did), correct (she said something wrong: say what is right), \
         ask_them (a yes or a choice she should ask for aloud). for: what this answers: the id of \
         her ask, or them when it is what they asked for aloud; then she says it, so name it (the \
         song, the number, the result). Without for it reaches her quietly. With no talk open it \
         is refused."
    }
    fn tier(&self) -> PermissionMode {
        PermissionMode::Read
    }
    fn args_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "kind": {"type": "string", "enum": KINDS, "description": "found, correct or ask_them."},
                "text": {"type": "string", "description": "What she should know, in a sentence or two."},
                "for": {"type": "string", "description": "What this answers: her ask's id (such as a57), or them when it is what they asked for aloud. Leave it out for what you found unasked."}
            },
            "required": ["kind", "text"]
        })
    }
    fn legacy_schema_entry(&self) -> Value {
        json!({
            "name": TELL_VOICE,
            "args": {"kind": "found|correct|ask_them", "text": "string", "for": "string?"},
            "returns": "told, or why not",
            "notes": "Tell your voice in a live talk what she should know for her next line."
        })
    }
    async fn execute(&self, tools: &Tools, call: ToolCall) -> Result<ToolResult> {
        let args: Args = serde_json::from_value(call.args)?;
        if !KINDS.contains(&args.kind.as_str()) || args.text.trim().is_empty() {
            bail!("kind must be found, correct or ask_them, with some text");
        }
        // A talk is open while the voice's turn keeps its place in the
        // session (`state_fs::running_places`, marked as the talk opens);
        // its mark's number tells this talk from the next.
        let (Some(manager), Some(sid)) = (tools.get_manager(), tools.session_id.as_deref()) else {
            bail!("no talk is open");
        };
        let Some(talk) = manager
            .global_sessions
            .running_places
            .mark_number(sid, Side::Voice)
        else {
            bail!("no talk is open");
        };
        if !first_time(sid, talk, &args.text) {
            bail!(ALREADY_TOLD);
        }
        Ok(ToolResult::Success("told".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A text is told once a talk: the same words again (whatever their
    /// case or spacing) are refused; another text, another session or the
    /// next talk take them.
    #[test]
    fn a_text_is_told_once_a_talk() {
        assert!(first_time("tv-s1", 1, "It is went, not goed."));
        assert!(!first_time("tv-s1", 1, "It is went, not goed."));
        assert!(!first_time("tv-s1", 1, "  it is WENT,  not goed. "));
        assert!(first_time("tv-s1", 1, "Level B1."));
        assert!(first_time("tv-s2", 1, "It is went, not goed."));
        assert!(first_time("tv-s1", 2, "It is went, not goed."));
        assert!(!first_time("tv-s1", 2, "It is went, not goed."));
    }
}
